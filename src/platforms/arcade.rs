use std::io::Read;
use std::path::Path;

use md5::{Digest, Md5};

use crate::input;
use crate::stream::{MAX_INPUT_BYTES, hash_cartridge_file};
use crate::{ErrorKind, GameInfo, HashError, Platform};

// These aliases are distinct identity prefixes, not names to canonicalize.
const SUBSYSTEMS: &[&[u8]] = &[
    b"nes",
    b"fds",
    b"sms",
    b"msx",
    b"ngp",
    b"pce",
    b"chf",
    b"sgx",
    b"tg16",
    b"msx1",
    b"neocd",
    b"coleco",
    b"sg1000",
    b"genesis",
    b"gamegear",
    b"megadriv",
    b"pcengine",
    b"channelf",
    b"spectrum",
    b"megadrive",
    b"supergrafx",
    b"zxspectrum",
    b"mastersystem",
    b"colecovision",
];

pub(crate) fn hash_arcade(path: &Path, include_metadata: bool) -> Result<GameInfo, HashError> {
    let resolved;
    let mut location = set_location(path.as_os_str().as_encoded_bytes());

    // Emulators pass absolute paths. A relative spelling that runs out of
    // components before naming the parent folder continues into the current
    // directory, so the subsystem prefix does not depend on where we run.
    if location.1.is_none() && !path.has_root() {
        resolved = std::path::absolute(path).map_err(|error| {
            HashError::io(
                format!("cannot resolve the folder of {}", path.display()),
                error,
            )
        })?;

        location = set_location(resolved.as_os_str().as_encoded_bytes());
    }

    let (Some(filename), parent) = location else {
        return Err(HashError::new(
            ErrorKind::MissingContent,
            format!("{} names no arcade set", path.display()),
        ));
    };

    // A trailing dot belongs to the name, as in rcheevos.
    let (stem, extension) = match filename.iter().rposition(|&byte| byte == b'.') {
        Some(dot) if dot + 1 < filename.len() => (&filename[..dot], Some(&filename[dot + 1..])),
        _ => (filename, None),
    };

    if extension.is_some_and(|extension| extension.eq_ignore_ascii_case(b"neo")) {
        return hash_neo_cart(path, include_metadata);
    }

    // Only the name is hashed, but a mistyped path must not yield an identity.
    std::fs::metadata(path)
        .map_err(|error| HashError::io(format!("cannot open input {}", path.display()), error))?;

    if stem.is_empty() {
        return Err(HashError::new(
            ErrorKind::MissingContent,
            format!("{} has an empty arcade set name", path.display()),
        ));
    }

    let mut md5 = Md5::new();

    // Extracted sets (no extension) never take the subsystem prefix.
    if extension.is_some()
        && let Some(parent) = parent
        // The reference prefixes only when the combined bytes fit its 128-byte C buffer.
        && parent.len() + 1 + stem.len() < 128
        && let Some(prefix) = SUBSYSTEMS.iter().find(|name| name.eq_ignore_ascii_case(parent))
    {
        md5.update(*prefix);
        md5.update(b"_");
    }

    md5.update(&stem[..stem.len().min(MAX_INPUT_BYTES as usize)]);

    Ok(Platform::Arcade.info(hex::encode(md5.finalize()), None))
}

/// The filename and parent folder name of `path` after lexical normalization:
/// empty and `.` components vanish and each `..` removes the name before it,
/// without following symlinks. Both separators count on every host, as in rcheevos.
fn set_location(path: &[u8]) -> (Option<&[u8]>, Option<&[u8]>) {
    let mut pending_parents = 0;

    let mut names =
        path.rsplit(|&byte| matches!(byte, b'/' | b'\\'))
            .filter(move |&name| match name {
                b"" | b"." => false,

                b".." => {
                    pending_parents += 1;
                    false
                }

                _ if pending_parents > 0 => {
                    pending_parents -= 1;
                    false
                }

                _ => true,
            });

    (names.next(), names.next())
}

const NEO_HEADER_BYTES: u64 = 4096;

pub(crate) fn neo_serial(cart: &[u8]) -> Option<String> {
    // NeoSD stores a 16-bit catalogue number in a 32-bit container field.
    // Some converters leave it blank; the 68K program has its own copy.
    let container_ngh = u32::from_le_bytes(cart[0x28..0x2c].try_into().unwrap());

    let ngh = if (1..0xffff).contains(&container_ngh) {
        container_ngh as u16
    } else {
        program_ngh(cart.get(NEO_HEADER_BYTES as usize..)?)?
    };

    // Catalogue numbers use hexadecimal digits: 0x0253 is displayed as 253.
    Some(format!("{ngh:03X}"))
}

fn program_ngh(program: &[u8]) -> Option<u16> {
    let header = program.get(0x100..0x10a)?;
    let word = [header[8], header[9]];

    // The signature tells us whether the program's 16-bit words were swapped.
    let ngh = match &header[..8] {
        b"EN-OEG\0O" => u16::from_le_bytes(word),
        b"NEO-GEO\0" => u16::from_be_bytes(word),
        _ => return None,
    };

    (ngh != 0 && ngh != u16::MAX).then_some(ngh)
}

fn hash_neo_cart(path: &Path, include_metadata: bool) -> Result<GameInfo, HashError> {
    let (mut file, metadata) = input::open(path)?;

    let mut magic = [0; 4];
    file.read_exact(&mut magic)
        .map_err(|error| HashError::io("cannot read Neo Geo cart signature", error))?;

    if magic != *b"NEO\x01" {
        return Err(HashError::new(
            ErrorKind::MalformedMedia,
            "invalid Neo Geo cart signature",
        ));
    }

    let size = metadata.len();

    if size < NEO_HEADER_BYTES {
        return Err(HashError::new(
            ErrorKind::TruncatedContent,
            "Neo Geo cart header is shorter than 4096 bytes",
        ));
    }

    if size == NEO_HEADER_BYTES {
        return Err(HashError::new(
            ErrorKind::MissingContent,
            "Neo Geo cart has no ROM payload",
        ));
    }

    hash_cartridge_file(
        &mut file,
        Platform::Arcade,
        "Neo Geo cart",
        size,
        NEO_HEADER_BYTES..size.min(NEO_HEADER_BYTES + MAX_INPUT_BYTES),
        include_metadata,
        false,
    )
}
