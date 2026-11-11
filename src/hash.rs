use std::borrow::Cow;
use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;

use disc_image::DiscImage;
use iso9660::{DirEntry, ISO_SECTOR, SectorSource, read_root};
use md5::{Digest, Md5};

use crate::{GameInfo, HashError, Platform, serial};

const MAX_INPUT_BYTES: u64 = 64 * 1024 * 1024;

/// Adapts a [`DiscImage`] to [`SectorSource`]; the orphan rule forbids a direct
/// impl here because both the trait and the type are foreign to this crate.
struct DiscSectors(DiscImage);

impl SectorSource for DiscSectors {
    fn read_lba(&mut self, lba: u64) -> io::Result<[u8; ISO_SECTOR]> {
        self.0.read_lba(lba)
    }

    fn stream_extent<F>(&mut self, lba: u64, size: u64, feed: F) -> io::Result<u64>
    where
        F: FnMut(&[u8]),
    {
        self.0.stream_extent(lba, size, feed)
    }
}

type TargetedIso<'a> = iso9660::TargetedIso<'a, DiscSectors>;

fn has_hint(path: &Path, platform: Platform) -> bool {
    path.extension().is_some_and(|extension| {
        platform
            .extensions()
            .iter()
            .any(|hint| extension.eq_ignore_ascii_case(hint))
    })
}

pub(crate) fn generate_hash(input: &Path, platform: Option<Platform>) -> Result<String, HashError> {
    Ok(inspect(input, false, platform)?.identity_md5)
}

pub(crate) fn game_info(input: &Path, platform: Option<Platform>) -> Result<GameInfo, HashError> {
    inspect(input, true, platform)
}

fn inspect(
    input: &Path,
    include_metadata: bool,
    platform: Option<Platform>,
) -> Result<GameInfo, HashError> {
    let input = resolve_playlists(input)?;
    let input = input.as_ref();

    if platform.is_none()
        && input
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("img"))
    {
        // Upstream has no IMG console mapping and hashes its unmodified prefix.
        return Ok(GameInfo {
            platform: None,
            serial: None,
            identity_md5: hash_file_prefix(input)?,
            file_crc32: None,
        });
    }

    let magic = probe_magic(input)?;

    if magic == *b"\0PBP" {
        if platform.is_some_and(|platform| platform != Platform::PlayStationPortable) {
            return unavailable("PBP media requires platform psp");
        }

        let identity_md5 = hash_file_prefix(input)?;
        let serial = include_metadata
            .then(|| serial::pbp_serial(input))
            .flatten();

        return Ok(Platform::PlayStationPortable.info(identity_md5, serial));
    }

    if platform == Some(Platform::NintendoDs)
        || (platform.is_none()
            && has_hint(input, Platform::NintendoDs))
    {
        return hash_nds(input, include_metadata);
    }

    // SNES extension hints (upstream's bs/fig/sfc/smc/swc) also cover aftermarket
    // ROMs with incomplete headers and outrank NES/FDS magic, as upstream selects
    // by extension. Explicit selection never consults these hints. Without a hint,
    // the header probe runs before optical media parsing.
    let snes_hint = has_hint(input, Platform::SuperNintendo);

    let has_nes_header = magic == *b"NES\x1a" || magic == *b"FDS\x1a";

    if platform == Some(Platform::NintendoEntertainmentSystem)
        || (platform.is_none()
            && ((has_nes_header && !snes_hint)
                || has_hint(input, Platform::NintendoEntertainmentSystem)))
    {
        return hash_nes(input, has_nes_header, include_metadata);
    }

    let require_snes_header = platform.is_none() && !snes_hint;

    if matches!(platform, None | Some(Platform::SuperNintendo))
        && let Some(info) = hash_snes(input, require_snes_header, include_metadata)?
    {
        return Ok(info);
    }

    let image = DiscImage::open(input).map_err(|error| HashError::new(error.to_string()))?;
    let mut disc = DiscSectors(image);
    let root = read_root(&mut disc).map_err(HashError::new)?;

    let Some(root) = root else {
        return unavailable("optical input has no ISO 9660 filesystem");
    };

    let mut iso = TargetedIso::new(&mut disc, root);

    let platform = match platform {
        Some(platform) => platform,
        None => detect_platform(&mut iso)?,
    };

    let (identity_md5, serial) = match platform {
        Platform::PlayStation => hash_ps1(&mut iso, include_metadata)?,
        Platform::PlayStation2 => hash_ps2(&mut iso, include_metadata)?,

        Platform::PlayStationPortable => {
            let identity_md5 = hash_psp_iso(&mut iso)?;

            let serial = if include_metadata {
                psp_serial(&mut iso)
            } else {
                None
            };

            (identity_md5, serial)
        }

        Platform::SuperNintendo | Platform::NintendoEntertainmentSystem | Platform::NintendoDs => {
            unreachable!("cartridge hashing precedes optical media parsing")
        }
    };

    Ok(platform.info(identity_md5, serial))
}

fn resolve_playlists(input: &Path) -> Result<Cow<'_, Path>, HashError> {
    let mut input = Cow::Borrowed(input);
    let mut visited = None;

    while input
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("m3u"))
    {
        let canonical = input.canonicalize().map_err(|error| {
            HashError::new(format!("cannot open playlist {}: {error}", input.display()))
        })?;

        if !visited.get_or_insert_with(HashSet::new).insert(canonical) {
            return Err(HashError::new(format!(
                "playlist cycle at {}",
                input.display()
            )));
        }

        input = Cow::Owned(first_playlist_disc(&input)?);
    }

    Ok(input)
}

fn first_playlist_disc(input: &Path) -> Result<PathBuf, HashError> {
    let mut file = File::open(input).map_err(|error| {
        HashError::new(format!("cannot open playlist {}: {error}", input.display()))
    })?;

    // Match rcheevos' 1023-byte scan window and C-string termination.
    let mut buffer = [0; 1023];

    let count = file.read(&mut buffer).map_err(|error| {
        HashError::new(format!("cannot read playlist {}: {error}", input.display()))
    })?;

    let contents = buffer[..count].split(|&byte| byte == 0).next().unwrap();

    for line in contents.split(|&byte| byte == b'\n') {
        if matches!(line.first(), Some(b'#' | b'\r')) {
            continue;
        }

        // Only trailing C whitespace is removed; leading spaces and quotes
        // belong to the filename, as in upstream's playlist reader.
        let end = line
            .iter()
            .rposition(|&byte| !matches!(byte, b' ' | b'\t'..=b'\r'))
            .map_or(0, |index| index + 1);

        let name = &line[..end];

        if name.is_empty() {
            continue;
        }

        let disc = playlist_filename(name)?;

        let absolute = matches!(name.first(), Some(b'/' | b'\\'))
            || name.get(1..3) == Some(b":\\")
            || name.windows(2).any(|pair| pair == b":/");

        return Ok(if absolute {
            disc.to_path_buf()
        } else {
            input.parent().unwrap_or_else(|| Path::new("")).join(disc)
        });
    }

    Err(HashError::new(format!(
        "playlist {} has no disc entry in its first 1023 bytes",
        input.display()
    )))
}

#[cfg(unix)]
fn playlist_filename(bytes: &[u8]) -> Result<&Path, HashError> {
    Ok(Path::new(std::ffi::OsStr::from_bytes(bytes)))
}

#[cfg(not(unix))]
fn playlist_filename(bytes: &[u8]) -> Result<&Path, HashError> {
    std::str::from_utf8(bytes)
        .map(Path::new)
        .map_err(|_| HashError::new("playlist disc filename is not valid UTF-8 on this platform"))
}

fn probe_magic(path: &Path) -> Result<[u8; 4], HashError> {
    let mut file = File::open(path).map_err(|error| {
        HashError::new(format!("cannot open input {}: {error}", path.display()))
    })?;

    let mut magic = [0; 4];
    file.read(&mut magic)
        .map_err(|error| HashError::new(error.to_string()))?;

    if magic != *b"\0PBP"
        && path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("pbp"))
    {
        return Err(HashError::new(format!(
            "{} has a .pbp extension but no \\0PBP magic at byte 0",
            path.display()
        )));
    }

    Ok(magic)
}

fn detect_platform(iso: &mut TargetedIso<'_>) -> Result<Platform, HashError> {
    if validate_psp(iso).unwrap_or(false) {
        return Ok(Platform::PlayStationPortable);
    }

    let ps2 = validate_ps2(iso).unwrap_or(false);
    let ps1 = validate_ps1(iso).unwrap_or(false);

    match (ps1, ps2) {
        (true, false) => Ok(Platform::PlayStation),
        (false, true) => Ok(Platform::PlayStation2),

        (true, true) => Err(HashError::new(
            "platform evidence is ambiguous across PlayStation and PlayStation 2; select a platform explicitly",
        )),

        (false, false) => {
            unavailable("platform is unknown; select a supported platform explicitly")
        }
    }
}

fn validate_ps1(iso: &mut TargetedIso<'_>) -> Result<bool, HashError> {
    if let Some(cnf) = system_cnf(iso)?
        && cnf.boot_name(BootKey::Boot).is_some()
    {
        return Ok(true);
    }

    let Some(entry) = iso.find_file("PSX.EXE").map_err(HashError::new)? else {
        return Ok(false);
    };

    Ok(iso
        .read_entry(&entry, entry.size.min(8))
        .map_err(|error| HashError::new(format!("cannot read {}: {error}", entry.name)))?
        .as_slice()
        == b"PS-X EXE")
}

fn validate_ps2(iso: &mut TargetedIso<'_>) -> Result<bool, HashError> {
    Ok(system_cnf(iso)?.is_some_and(|cnf| cnf.boot_name(BootKey::Boot2).is_some()))
}

fn validate_psp(iso: &mut TargetedIso<'_>) -> Result<bool, HashError> {
    Ok(iso
        .find_file("PSP_GAME/PARAM.SFO")
        .map_err(HashError::new)?
        .is_some()
        && iso
            .find_file("PSP_GAME/SYSDIR/EBOOT.BIN")
            .map_err(HashError::new)?
            .is_some())
}

fn hash_ps1(
    iso: &mut TargetedIso<'_>,
    include_serial: bool,
) -> Result<(String, Option<String>), HashError> {
    let boot_target = match system_cnf(iso)? {
        Some(cnf) => match cnf.boot_target(BootKey::Boot) {
            Some(target) => iso
                .find_file(&target.lookup_name)
                .map_err(HashError::new)?
                .map(|entry| (target.identity_name, entry, true)),

            None => None,
        },

        None => None,
    };

    let target = match boot_target {
        Some(target) => Some(target),

        None => iso
            .find_file("PSX.EXE")
            .map_err(HashError::new)?
            .map(|entry| (b"PSX.EXE".to_vec(), entry, false)),
    };

    let Some((identity_name, entry, from_boot)) = target else {
        return unavailable("could not resolve the BOOT target or root PSX.EXE");
    };

    let prefix = read_exact(iso, &entry, 32)?;

    let selected = if prefix.starts_with(b"PS-X EXE") {
        u64::from(u32::from_le_bytes([
            prefix[0x1c],
            prefix[0x1d],
            prefix[0x1e],
            prefix[0x1f],
        ]))
        .saturating_add(2048)
        .min(MAX_INPUT_BYTES)
    } else {
        entry.size.min(MAX_INPUT_BYTES)
    };

    let identity_md5 = hash_named_entry(iso, &identity_name, &entry, selected)?;

    let serial = (include_serial && from_boot)
        .then(|| serial::console_serial(&String::from_utf8_lossy(&identity_name)))
        .flatten();

    Ok((identity_md5, serial))
}

fn hash_ps2(
    iso: &mut TargetedIso<'_>,
    include_serial: bool,
) -> Result<(String, Option<String>), HashError> {
    let Some(cnf) = system_cnf(iso)? else {
        return unavailable("SYSTEM.CNF is unavailable");
    };

    let Some(target) = cnf.boot_target(BootKey::Boot2) else {
        return unavailable("SYSTEM.CNF has no resolvable BOOT2 target");
    };

    let Some(entry) = iso.find_file(&target.lookup_name).map_err(HashError::new)? else {
        return unavailable(format!(
            "BOOT2 target {} does not resolve to a file",
            target.lookup_name
        ));
    };

    let selected = entry.size.min(MAX_INPUT_BYTES);
    let identity_md5 = hash_named_entry(iso, &target.identity_name, &entry, selected)?;

    let serial = include_serial
        .then(|| serial::console_serial(&target.lookup_name))
        .flatten();

    Ok((identity_md5, serial))
}

fn hash_named_entry(
    iso: &mut TargetedIso<'_>,
    identity_name: &[u8],
    entry: &DirEntry,
    selected: u64,
) -> Result<String, HashError> {
    let mut md5 = Md5::new();
    md5.update(identity_name);

    iso.stream_entry(entry, selected, |bytes| md5.update(bytes))
        .map_err(|error| {
            HashError::new(format!(
                "cannot supply all {selected} selected bytes from {}: {error}",
                String::from_utf8_lossy(identity_name)
            ))
        })?;

    Ok(hex::encode(md5.finalize()))
}

fn hash_psp_iso(iso: &mut TargetedIso<'_>) -> Result<String, HashError> {
    let Some(param) = iso
        .find_file("PSP_GAME/PARAM.SFO")
        .map_err(HashError::new)?
    else {
        return unavailable("PSP_GAME/PARAM.SFO is unavailable");
    };

    let Some(eboot) = iso
        .find_file("PSP_GAME/SYSDIR/EBOOT.BIN")
        .map_err(HashError::new)?
    else {
        return unavailable("PSP_GAME/SYSDIR/EBOOT.BIN is unavailable");
    };

    let mut md5 = Md5::new();
    stream_psp_entry(
        iso,
        &param,
        param.size.min(MAX_INPUT_BYTES),
        "PARAM.SFO",
        &mut md5,
    )?;

    stream_psp_entry(
        iso,
        &eboot,
        eboot.size.min(MAX_INPUT_BYTES),
        "EBOOT.BIN",
        &mut md5,
    )?;

    Ok(hex::encode(md5.finalize()))
}

fn psp_serial(iso: &mut TargetedIso<'_>) -> Option<String> {
    let param = iso.find_file("PSP_GAME/PARAM.SFO").ok()??;

    let data = iso
        .read_entry(&param, param.size.min(MAX_INPUT_BYTES))
        .ok()?;

    serial::sfo_serial(&data)
}

fn stream_psp_entry(
    iso: &mut TargetedIso<'_>,
    entry: &DirEntry,
    selected: u64,
    label: &str,
    md5: &mut Md5,
) -> Result<(), HashError> {
    iso.stream_entry(entry, selected, |bytes| md5.update(bytes))
        .map_err(|error| {
            HashError::new(format!("cannot supply all selected {label} bytes: {error}"))
        })?;

    Ok(())
}

fn hash_nds(path: &Path, include_crc32: bool) -> Result<GameInfo, HashError> {
    const BANNER_SIZE: usize = 0xa00;

    let mut file = File::open(path).map_err(|error| {
        HashError::new(format!(
            "cannot open Nintendo DS ROM {}: {error}",
            path.display()
        ))
    })?;

    let mut header = [0; 512];
    file.read_exact(&mut header)
        .map_err(|error| HashError::new(format!("cannot read Nintendo DS header: {error}")))?;

    let start = if header[..4] == [0x2e, 0, 0, 0xea] && header[0xb0..0xb4] == [0x44, 0x46, 0x96, 0]
    {
        // SuperCard offsets are relative to the ROM after its 512-byte wrapper.
        file.read_exact(&mut header).map_err(|error| {
            HashError::new(format!(
                "cannot read Nintendo DS header after SuperCard wrapper: {error}"
            ))
        })?;

        512
    } else {
        0
    };

    let word = |index| {
        u64::from(u32::from_le_bytes(
            header[index..index + 4].try_into().unwrap(),
        ))
    };

    let arm9_offset = word(0x20);
    let arm9_size = word(0x2c);
    let arm7_offset = word(0x30);
    let arm7_size = word(0x3c);
    let banner_offset = word(0x68);

    if arm9_size + arm7_size > 16 * 1024 * 1024 {
        return unavailable("Nintendo DS ARM9 and ARM7 code sizes exceed 16 MiB");
    }

    let mut md5 = Md5::new();
    md5.update(&header[..0x160]);
    let mut buffer = [0; 64 * 1024];

    for (offset, size, name) in [
        (arm9_offset, arm9_size, "ARM9"),
        (arm7_offset, arm7_size, "ARM7"),
    ] {
        file.seek(SeekFrom::Start(start + offset))
            .map_err(|error| HashError::new(format!("cannot seek Nintendo DS {name}: {error}")))?;

        let mut remaining = size;

        while remaining != 0 {
            let wanted = remaining.min(buffer.len() as u64) as usize;
            file.read_exact(&mut buffer[..wanted]).map_err(|error| {
                HashError::new(format!(
                    "cannot supply all {size} selected Nintendo DS {name} bytes: {error}"
                ))
            })?;

            md5.update(&buffer[..wanted]);
            remaining -= wanted as u64;
        }
    }

    // Upstream hashes a fixed banner prefix, zero-padding short homebrew banners.
    file.seek(SeekFrom::Start(start + banner_offset))
        .map_err(|error| HashError::new(format!("cannot seek Nintendo DS banner: {error}")))?;

    buffer[..BANNER_SIZE].fill(0);
    let mut filled = 0;

    while filled < BANNER_SIZE {
        let count = file
            .read(&mut buffer[filled..BANNER_SIZE])
            .map_err(|error| HashError::new(format!("cannot read Nintendo DS banner: {error}")))?;

        if count == 0 {
            break;
        }

        filled += count;
    }

    md5.update(&buffer[..BANNER_SIZE]);

    let file_crc32 = if include_crc32 {
        Some(hash_file_crc32(&mut file, &mut buffer, "Nintendo DS ROM")?)
    } else {
        None
    };

    Ok(GameInfo {
        file_crc32,
        ..Platform::NintendoDs.info(hex::encode(md5.finalize()), None)
    })
}

fn hash_nes(path: &Path, has_header: bool, include_crc32: bool) -> Result<GameInfo, HashError> {
    let mut file = File::open(path).map_err(|error| {
        HashError::new(format!("cannot open NES ROM {}: {error}", path.display()))
    })?;

    // Match upstream: cap before stripping only the 16-byte NES/FDS header.
    // Trainers, trailing data, and even header-only inputs are hashed as-is.
    let file_size = file
        .metadata()
        .map_err(|error| HashError::new(error.to_string()))?
        .len();
    let size = file_size.min(MAX_INPUT_BYTES);

    let start = if size > 16 && has_header { 16 } else { 0 };

    hash_cartridge_file(
        &mut file,
        Platform::NintendoEntertainmentSystem,
        "NES ROM",
        file_size,
        start..size,
        include_crc32,
    )
}

fn has_snes_header(file: &mut File, start: u64, size: u64) -> Result<bool, HashError> {
    // Content probe for inputs without a SNES-specific extension or selection.
    // Slow/FastROM share mapping modes after masking bit 4.
    const HEADERS: [(u64, &[u8]); 4] = [
        (0x7fc0, &[0x20, 0x22, 0x23]),
        (0xffc0, &[0x21, 0x2a]),
        (0x407fc0, &[0x20, 0x22, 0x23]),
        (0x40ffc0, &[0x25]),
    ];

    for (offset, modes) in HEADERS {
        if offset + 64 > size {
            continue;
        }

        let mut header = [0; 64];
        file.seek(SeekFrom::Start(start + offset))
            .and_then(|_| file.read_exact(&mut header))
            .map_err(|error| HashError::new(format!("cannot read SNES header: {error}")))?;

        let complement = u16::from_le_bytes([header[0x1c], header[0x1d]]);
        let checksum = u16::from_le_bytes([header[0x1e], header[0x1f]]);
        let reset = u16::from_le_bytes([header[0x3c], header[0x3d]]);

        if modes.contains(&(header[0x15] & 0xef))
            && checksum ^ complement == 0xffff
            && reset >= 0x8000
        {
            return Ok(true);
        }
    }

    Ok(false)
}

fn hash_snes(
    path: &Path,
    detect: bool,
    include_crc32: bool,
) -> Result<Option<GameInfo>, HashError> {
    let mut file = File::open(path).map_err(|error| {
        HashError::new(format!("cannot open SNES ROM {}: {error}", path.display()))
    })?;

    // Upstream buffers at most 64 MiB BEFORE testing for a 512-byte header.
    let file_size = file
        .metadata()
        .map_err(|error| HashError::new(error.to_string()))?
        .len();
    let size = file_size.min(MAX_INPUT_BYTES);

    let start = if size % 0x2000 == 512 { 512 } else { 0 };
    let selected = size - start;

    if detect && !has_snes_header(&mut file, start, selected)? {
        return Ok(None);
    }

    if selected == 0 {
        return unavailable("SNES ROM has no cartridge payload");
    }

    hash_cartridge_file(
        &mut file,
        Platform::SuperNintendo,
        "SNES ROM",
        file_size,
        start..size,
        include_crc32,
    )
    .map(Some)
}

/// Hashes the identity range and, when requested, the complete file in one pass.
fn hash_cartridge_file(
    file: &mut File,
    platform: Platform,
    label: &str,
    file_size: u64,
    identity_range: Range<u64>,
    include_crc32: bool,
) -> Result<GameInfo, HashError> {
    let (scope, mut position, end) = if include_crc32 {
        ("complete", 0, file_size)
    } else {
        ("selected", identity_range.start, identity_range.end)
    };
    let total = end - position;

    file.seek(SeekFrom::Start(position))
        .map_err(|error| HashError::new(format!("cannot seek {label}: {error}")))?;

    let mut md5 = Md5::new();
    let mut crc32 = include_crc32.then(crc32fast::Hasher::new);
    let mut buffer = [0; 64 * 1024];

    while position < end {
        let wanted = (end - position).min(buffer.len() as u64) as usize;

        file.read_exact(&mut buffer[..wanted]).map_err(|error| {
            HashError::new(format!(
                "cannot supply all {total} {scope} {label} bytes: {error}"
            ))
        })?;

        let chunk = &buffer[..wanted];

        if let Some(crc32) = &mut crc32 {
            crc32.update(chunk);
        }

        // Clip the identity range to this chunk; headers and over-cap bytes fall outside it.
        let chunk_len = wanted as u64;
        let identity_start = identity_range.start.saturating_sub(position).min(chunk_len) as usize;
        let identity_end = identity_range.end.saturating_sub(position).min(chunk_len) as usize;

        if identity_start < identity_end {
            md5.update(&chunk[identity_start..identity_end]);
        }

        position += chunk_len;
    }

    Ok(GameInfo {
        file_crc32: crc32.map(|crc32| hex::encode(crc32.finalize().to_be_bytes())),
        ..platform.info(hex::encode(md5.finalize()), None)
    })
}

/// Computes the IEEE CRC32 of every byte in `file`, reusing `buffer` for reads.
fn hash_file_crc32(file: &mut File, buffer: &mut [u8], label: &str) -> Result<String, HashError> {
    file.rewind()
        .map_err(|error| HashError::new(format!("cannot rewind {label} for CRC32: {error}")))?;

    let size = file
        .metadata()
        .map_err(|error| HashError::new(error.to_string()))?
        .len();

    let mut crc32 = crc32fast::Hasher::new();
    let mut remaining = size;

    while remaining != 0 {
        let wanted = remaining.min(buffer.len() as u64) as usize;

        file.read_exact(&mut buffer[..wanted]).map_err(|error| {
            HashError::new(format!(
                "cannot supply all {size} {label} bytes for CRC32: {error}"
            ))
        })?;

        crc32.update(&buffer[..wanted]);
        remaining -= wanted as u64;
    }

    Ok(hex::encode(crc32.finalize().to_be_bytes()))
}

fn hash_file_prefix(path: &Path) -> Result<String, HashError> {
    let mut file = File::open(path).map_err(|error| {
        HashError::new(format!("cannot open input {}: {error}", path.display()))
    })?;

    let selected = file
        .metadata()
        .map_err(|error| HashError::new(error.to_string()))?
        .len()
        .min(MAX_INPUT_BYTES);

    let mut md5 = Md5::new();
    let mut remaining = selected;
    let mut buffer = [0; 64 * 1024];

    while remaining != 0 {
        let wanted = remaining.min(buffer.len() as u64) as usize;

        let read = file.read(&mut buffer[..wanted]).map_err(|error| {
            HashError::new(format!("cannot read selected input prefix: {error}"))
        })?;

        if read == 0 {
            return unavailable(format!(
                "input ended before all {selected} selected bytes were available"
            ));
        }

        md5.update(&buffer[..read]);
        remaining -= read as u64;
    }

    Ok(hex::encode(md5.finalize()))
}

fn read_exact(
    iso: &mut TargetedIso<'_>,
    entry: &DirEntry,
    size: u64,
) -> Result<Vec<u8>, HashError> {
    if entry.size < size {
        return unavailable(format!(
            "{} is only {} bytes; {size} bytes are required for identity selection",
            entry.name, entry.size
        ));
    }

    iso.read_entry(entry, size).map_err(|error| {
        HashError::new(format!(
            "cannot read identity-selection prefix from {}: {error}",
            entry.name
        ))
    })
}

fn unavailable<T>(message: impl Into<String>) -> Result<T, HashError> {
    Err(HashError::new(format!(
        "RetroAchievements-compatible hash unavailable: {}",
        message.into()
    )))
}

/// rcheevos reads at most this many bytes of `SYSTEM.CNF`'s first sector.
const SYSTEM_CNF_BYTES: usize = 2047;
/// rcheevos copies boot names into a 64-byte C string.
const MAX_BOOT_NAME_BYTES: usize = 63;

/// The C-string view of `SYSTEM.CNF` that rcheevos scans.
pub(crate) struct SystemCnf {
    text: Vec<u8>,
}

/// The boot directive keys and device prefixes rcheevos recognizes.
#[derive(Clone, Copy)]
pub(crate) enum BootKey {
    /// PlayStation `BOOT = cdrom:\NAME;1`.
    Boot,
    /// PlayStation 2 `BOOT2 = cdrom0:\NAME;1`.
    Boot2,
}

impl BootKey {
    const fn key(self) -> &'static [u8] {
        match self {
            Self::Boot => b"BOOT",
            Self::Boot2 => b"BOOT2",
        }
    }

    const fn device_prefix(self) -> &'static [u8] {
        match self {
            Self::Boot => b"cdrom:",
            Self::Boot2 => b"cdrom0:",
        }
    }
}

/// C `isspace` in the "C" locale, which includes vertical tab.
fn is_c_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

fn skip_c_space(text: &[u8], mut position: usize) -> usize {
    while text.get(position).copied().is_some_and(is_c_space) {
        position += 1;
    }

    position
}

impl SystemCnf {
    fn parse(sector: &[u8]) -> Self {
        let text = &sector[..sector.len().min(SYSTEM_CNF_BYTES)];
        let end = text
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(text.len());

        Self {
            text: text[..end].to_vec(),
        }
    }

    /// Raw boot name bytes from the first line starting with `key` followed
    /// by `=`, mirroring rcheevos `rc_hash_find_playstation_executable`: the
    /// key is case-sensitive and must start a line, the device prefix is
    /// optional, only leading backslashes are stripped, and the name ends at
    /// whitespace or `;`.
    pub(crate) fn boot_name(&self, key: BootKey) -> Option<&[u8]> {
        let text = self.text.as_slice();
        let mut position = 0;

        while position < text.len() {
            if text[position..].starts_with(key.key()) {
                position = skip_c_space(text, position + key.key().len());

                if text.get(position) == Some(&b'=') {
                    position = skip_c_space(text, position + 1);

                    if text[position..].starts_with(key.device_prefix()) {
                        position += key.device_prefix().len();
                    }

                    while text.get(position) == Some(&b'\\') {
                        position += 1;
                    }

                    let start = position;

                    while text
                        .get(position)
                        .is_some_and(|byte| !is_c_space(*byte) && *byte != b';')
                    {
                        position += 1;
                    }

                    let name = &text[start..position];

                    return Some(&name[..name.len().min(MAX_BOOT_NAME_BYTES)]);
                }
            }

            position = text[position..]
                .iter()
                .position(|byte| *byte == b'\n')
                .map_or(text.len(), |offset| position + offset + 1);
        }

        None
    }

    /// Resolve the boot directive to a lookup path and the exact name bytes
    /// that enter the identity hash.
    pub(crate) fn boot_target(&self, key: BootKey) -> Option<BootTarget> {
        let identity_name = self.boot_name(key)?;
        // ISO 9660 names are ASCII and never contain `/`; rcheevos treats `/`
        // as part of the name, so such targets cannot resolve there either.
        let lookup_name = std::str::from_utf8(identity_name)
            .ok()
            .filter(|name| !name.is_empty() && !name.contains('/'))?;

        Some(BootTarget {
            lookup_name: lookup_name.to_owned(),
            identity_name: identity_name.to_vec(),
        })
    }
}

pub(crate) struct BootTarget {
    pub(crate) lookup_name: String,
    pub(crate) identity_name: Vec<u8>,
}

pub(crate) fn system_cnf(iso: &mut TargetedIso<'_>) -> Result<Option<SystemCnf>, HashError> {
    let Some(entry) = iso.find_file("SYSTEM.CNF")? else {
        return Ok(None);
    };

    let sector = iso
        .read_first_sector(&entry)
        .map_err(|error| HashError::new(format!("cannot read SYSTEM.CNF: {error}")))?;

    Ok(Some(SystemCnf::parse(&sector)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boot(text: &[u8], key: BootKey) -> Option<Vec<u8>> {
        SystemCnf::parse(text).boot_name(key).map(<[u8]>::to_vec)
    }

    /// `(SYSTEM.CNF text, key, expected boot name bytes)`.
    type BootCase = (&'static [u8], BootKey, Option<&'static [u8]>);

    #[test]
    fn boot_names_follow_rcheevos_scanning_rules() {
        let cases: &[BootCase] = &[
            (
                b"BOOT = cdrom:\\SLUS_000.01;1\r\n",
                BootKey::Boot,
                Some(b"SLUS_000.01"),
            ),
            (
                b"BOOT=cdrom:SCES_123.45",
                BootKey::Boot,
                Some(b"SCES_123.45"),
            ),
            (
                b"BOOT2 = cdrom0:\\SLUS_200.02;1\n",
                BootKey::Boot2,
                Some(b"SLUS_200.02"),
            ),
            // The PS2 device prefix is optional, as in rcheevos.
            (
                b"BOOT2 = \\SLES_500.03;1\n",
                BootKey::Boot2,
                Some(b"SLES_500.03"),
            ),
            // BOOT does not match a BOOT2 line, and keys are case-sensitive.
            (b"BOOT2 = cdrom0:\\A;1\n", BootKey::Boot, None),
            (b"boot = cdrom:\\A;1\n", BootKey::Boot, None),
            // Keys must start a line; the first matching line wins.
            (
                b"  BOOT = cdrom:\\A;1\nBOOT = cdrom:\\B;1\nBOOT = cdrom:\\C;1\n",
                BootKey::Boot,
                Some(b"B"),
            ),
            // Subdirectories are preserved; `/` is not stripped.
            (
                b"BOOT = cdrom:\\DATA\\MAIN.EXE;1\n",
                BootKey::Boot,
                Some(b"DATA\\MAIN.EXE"),
            ),
            (b"BOOT = /MAIN.EXE\n", BootKey::Boot, Some(b"/MAIN.EXE")),
            // NUL ends the C string before later directives.
            (b"VMODE = NTSC\n\0BOOT = cdrom:\\A;1\n", BootKey::Boot, None),
            (b"BOOT = cdrom:\\NAME\0\0\0", BootKey::Boot, Some(b"NAME")),
            // Non-UTF-8 bytes are preserved raw.
            (
                b"BOOT = cdrom:\\\xff\xfe;1\n",
                BootKey::Boot,
                Some(b"\xff\xfe"),
            ),
        ];

        for (text, key, expected) in cases {
            assert_eq!(
                boot(text, *key).as_deref(),
                *expected,
                "{}",
                String::from_utf8_lossy(text)
            );
        }
    }

    #[test]
    fn boot_names_are_bounded_like_rcheevos() {
        let mut text = b"BOOT = cdrom:\\".to_vec();
        text.extend_from_slice(&[b'A'; 100]);
        assert_eq!(
            boot(&text, BootKey::Boot).unwrap().len(),
            MAX_BOOT_NAME_BYTES
        );

        // Only the first 2047 bytes of the sector are scanned.
        let mut sector = vec![b'\n'; SYSTEM_CNF_BYTES];
        sector.extend_from_slice(b"BOOT = cdrom:\\A;1\n");
        assert_eq!(boot(&sector, BootKey::Boot), None);
    }

    #[test]
    fn unresolvable_names_have_no_lookup_target() {
        for text in [
            &b"BOOT = /MAIN.EXE\n"[..],
            b"BOOT = cdrom:\\\xff;1\n",
            b"BOOT = cdrom:;1\n",
        ] {
            assert!(SystemCnf::parse(text).boot_target(BootKey::Boot).is_none());
        }
    }
}
