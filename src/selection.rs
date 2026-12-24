use std::fs::File;
use std::path::Path;

use crate::input::probe_magic;
use crate::media::TargetedIso;
use crate::platforms::gamecube_wii::NintendoFormat;
use crate::platforms::nes::NesHeader;
use crate::platforms::{gamecube_wii, mega_drive, ps1, ps2, psp, snes};
use crate::{ErrorKind, HashError, Platform};

pub(crate) enum FileSelection {
    GenericPrefix,
    PspPbp,
    RawCartridge(Platform),
    Nintendo64,
    NintendoDs,
    Nes { header: Option<NesHeader> },
    Snes,
    Nintendo(NintendoFormat),
    Optical,
}

pub(crate) fn hinted_platform(path: &Path) -> Option<Platform> {
    // Match the literal suffix as rcheevos does. Even `.zip` is an Arcade
    // input (with an empty set name); Path::extension treats it as extensionless.
    let bytes = path.as_os_str().as_encoded_bytes();
    let extension = &bytes[bytes.iter().rposition(|&byte| byte == b'.')? + 1..];

    Platform::ALL.iter().copied().find(|platform| {
        platform
            .extensions()
            .iter()
            .any(|hint| extension.eq_ignore_ascii_case(hint.as_bytes()))
    })
}

/// Raw cartridges use the named bytes regardless of magic. N64 validates its
/// own byte order; selected GameCube and Wii inputs check their own signatures
/// before probing for PBP.
pub(crate) fn select_file(
    path: &Path,
    selected: Option<Platform>,
    explicit: bool,
    file: &mut File,
    size: u64,
) -> Result<FileSelection, HashError> {
    if selected.is_none()
        && path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("img"))
    {
        return Ok(FileSelection::GenericPrefix);
    }

    let selection = match selected {
        Some(
            raw @ (Platform::GameBoyAdvance
            | Platform::GameBoyColor
            | Platform::GameBoy
            | Platform::MegaDrive),
        ) => return Ok(FileSelection::RawCartridge(raw)),
        Some(Platform::Nintendo64) => return Ok(FileSelection::Nintendo64),
        Some(platform @ (Platform::GameCube | Platform::Wii)) => {
            return gamecube_wii::probe(file, size, selected)?
                .map(FileSelection::Nintendo)
                .ok_or_else(|| {
                    let message = if platform == Platform::GameCube {
                        "not a GameCube disc"
                    } else {
                        "not a supported Wii disc or WAD"
                    };

                    HashError::new(ErrorKind::UnsupportedMedia, message)
                });
        }
        Some(Platform::Arcade) => unreachable!("Arcade selects by path before opening the file"),
        Some(Platform::NintendoDs) => Some(FileSelection::NintendoDs),
        Some(Platform::SuperNintendo) => Some(FileSelection::Snes),
        Some(Platform::PlayStation | Platform::PlayStation2 | Platform::PlayStationPortable) => {
            Some(FileSelection::Optical)
        }
        Some(Platform::NintendoEntertainmentSystem) | None => None,
    };

    let magic = probe_magic(file, path)?;

    if magic == *b"\0PBP" {
        if explicit && selected != Some(Platform::PlayStationPortable) {
            return Err(HashError::new(
                ErrorKind::UnsupportedMedia,
                "PBP media requires platform psp",
            ));
        }

        return Ok(FileSelection::PspPbp);
    }

    if let Some(selection) = selection {
        return Ok(selection);
    }

    let header = NesHeader::from_magic(magic);

    if header.is_some() || selected == Some(Platform::NintendoEntertainmentSystem) {
        return Ok(FileSelection::Nes { header });
    }

    // A single byte is enough to choose byte order for a known N64 input,
    // but require a full cartridge signature to identify ambiguous files.
    if matches!(
        u32::from_be_bytes(magic),
        0x80371240 | 0x37804012 | 0x40123780
    ) {
        return Ok(FileSelection::Nintendo64);
    }

    if let Some(format) = gamecube_wii::probe(file, size, None)? {
        return Ok(FileSelection::Nintendo(format));
    }

    // Sega CD's SEGADISCSYSTEM volume header can precede a Genesis ROM header.
    if magic != *b"SEGA" && mega_drive::probe(file, size)? {
        return Ok(FileSelection::RawCartridge(Platform::MegaDrive));
    }

    if snes::probe(file, size)? {
        return Ok(FileSelection::Snes);
    }

    Ok(FileSelection::Optical)
}

/// Detect an optical platform the way the pre-0.3 releases did: one probe's
/// unreadable or malformed metadata never masks another platform's valid
/// evidence. Probe errors surface only when no platform is evidenced.
pub(crate) fn detect_platform(iso: &mut TargetedIso<'_>) -> Result<Platform, HashError> {
    let psp = psp::validate_psp(iso);

    if matches!(psp, Ok(true)) {
        return Ok(Platform::PlayStationPortable);
    }

    let ps2 = ps2::validate_ps2(iso);
    let ps1 = ps1::validate_ps1(iso);

    match (ps1, ps2) {
        (Ok(true), Ok(true)) => Err(HashError::new(
            ErrorKind::AmbiguousPlatform,
            "platform evidence is ambiguous across PlayStation and PlayStation 2; select a platform explicitly",
        )),
        (Ok(true), _) => Ok(Platform::PlayStation),
        (_, Ok(true)) => Ok(Platform::PlayStation2),
        (ps1, ps2) => {
            // Absence is a negative probe; report the first failed probe so a
            // damaged image is not misreported as an unknown platform.
            psp.and(ps2).and(ps1)?;

            Err(HashError::new(
                ErrorKind::UnknownPlatform,
                "platform is unknown; select a supported platform explicitly",
            ))
        }
    }
}
