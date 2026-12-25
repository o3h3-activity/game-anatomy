use std::borrow::Cow;
use std::path::Path;

use disc_image::DiscTrack;
use iso9660::read_root;

use crate::input::{open, resolve_playlists};
use crate::media::{DiscSectors, TargetedIso};
use crate::platforms::{arcade, gamecube_wii, n64, nds, nes, ps1, ps2, psp, saturn, snes};
use crate::selection::{FileSelection, detect_platform, hinted_platform, select_file};
use crate::{ErrorKind, GameInfo, HashError, Platform, stream};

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

    // A standalone input is a regular file named directly, not a playlist entry.
    let named_directly = matches!(input, Cow::Borrowed(_));
    let input = input.as_ref();

    let selected = platform.or_else(|| hinted_platform(input));

    if selected == Some(Platform::Arcade) {
        return arcade::hash_arcade(input, include_metadata);
    }

    let (mut file, metadata) = open(input)?;
    let size = metadata.len();
    let standalone = named_directly && metadata.is_file();

    match select_file(input, selected, platform.is_some(), &mut file, size)? {
        FileSelection::GenericPrefix => {
            return Ok(GameInfo {
                platform: None,
                serial: None,
                identity_md5: stream::hash_file_prefix(&mut file, size)?,
                file_crc32: None,
                file_md5: None,
            });
        }
        FileSelection::PspPbp => return psp::hash_pbp(&mut file, size, include_metadata),
        FileSelection::RawCartridge(platform) => {
            return stream::hash_cartridge_file(
                &mut file,
                platform,
                platform.display_name(),
                size,
                0..size.min(stream::MAX_INPUT_BYTES),
                include_metadata,
                false,
            );
        }
        FileSelection::Nintendo64 => return n64::hash_n64(&mut file, size, include_metadata),
        FileSelection::NintendoDs => return nds::hash_nds(&mut file, size, include_metadata),
        FileSelection::Nes { header } => {
            return nes::hash_nes(&mut file, size, header, include_metadata, standalone);
        }
        FileSelection::Snes => {
            return snes::hash_snes(&mut file, size, include_metadata, standalone);
        }

        FileSelection::Nintendo(format) => {
            // On ISO, PlayStation and Saturn precede Nintendo disc magic.
            if selected.is_none()
                && input
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("iso"))
            {
                match inspect_optical(input, None, include_metadata) {
                    Err(error) if error.kind() != ErrorKind::AmbiguousPlatform => {}
                    result => return result,
                }
            }

            return gamecube_wii::hash(&mut file, size, format, include_metadata);
        }
        FileSelection::Optical => {}
    }

    // Disc containers own their selected track and may resolve another file via CUE.
    drop(file);
    inspect_optical(input, platform, include_metadata)
}

fn inspect_optical(
    input: &Path,
    platform: Option<Platform>,
    include_metadata: bool,
) -> Result<GameInfo, HashError> {
    let mut track = DiscTrack::open(input)?;
    if matches!(platform, None | Some(Platform::SegaSaturn))
        && let Some(header) = saturn::Header::read(&mut track, platform.is_some())?
    {
        // Only a successful earlier algorithm outranks a Saturn header.
        // The C iterator tries PS2 then PSP on ISO, PS1 then PS2 on CUE/BIN.
        if platform.is_none()
            && let Ok((mut disc, root)) = open_iso(track)
        {
            let priority = if input
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("iso"))
            {
                [Platform::PlayStation2, Platform::PlayStationPortable]
            } else {
                [Platform::PlayStation, Platform::PlayStation2]
            };
            let mut iso = TargetedIso::new(&mut disc, root);
            for candidate in priority {
                if let Ok(info) = hash_iso(&mut iso, candidate, include_metadata) {
                    return Ok(info);
                }
            }
        }
        return Ok(header.hash(include_metadata));
    }

    let (mut disc, root) = open_iso(track)?;
    let mut iso = TargetedIso::new(&mut disc, root);
    let platform = match platform {
        Some(platform) => platform,
        None => detect_platform(&mut iso)?,
    };
    hash_iso(&mut iso, platform, include_metadata)
}

fn open_iso(track: DiscTrack) -> Result<(DiscSectors, iso9660::DirEntry), HashError> {
    let mut disc = DiscSectors(track.into_image()?);
    let root = read_root(&mut disc)?.ok_or_else(|| {
        HashError::new(
            ErrorKind::UnsupportedMedia,
            "optical input has no ISO 9660 filesystem",
        )
    })?;

    Ok((disc, root))
}

fn hash_iso(
    iso: &mut TargetedIso<'_>,
    platform: Platform,
    include_metadata: bool,
) -> Result<GameInfo, HashError> {
    let (identity_md5, serial) = match platform {
        Platform::PlayStation => ps1::hash_ps1(iso, include_metadata)?,
        Platform::PlayStation2 => ps2::hash_ps2(iso, include_metadata)?,
        Platform::PlayStationPortable => psp::hash_iso(iso, include_metadata)?,
        Platform::SegaSaturn
        | Platform::SuperNintendo
        | Platform::NintendoEntertainmentSystem
        | Platform::NintendoDs
        | Platform::GameBoyAdvance
        | Platform::GameBoyColor
        | Platform::GameBoy
        | Platform::MegaDrive
        | Platform::Atari2600
        | Platform::MasterSystem
        | Platform::GameGear
        | Platform::Arcade
        | Platform::Nintendo64
        | Platform::Wii
        | Platform::GameCube => unreachable!("non-ISO 9660 selections are handled above"),
    };

    Ok(platform.info(identity_md5, serial))
}
