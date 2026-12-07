use std::fs::File;
use std::path::Path;

use crate::input::probe_magic;
use crate::media::TargetedIso;
use crate::platforms::nes::NesHeader;
use crate::platforms::{ps1, ps2, psp, snes};
use crate::{ErrorKind, HashError, Platform};

pub(crate) enum FileSelection {
    GenericPrefix,
    PspPbp,
    NintendoDs,
    Nes { header: Option<NesHeader> },
    Snes,
    Optical,
}

fn has_hint(path: &Path, platform: Platform) -> bool {
    path.extension().is_some_and(|extension| {
        platform
            .extensions()
            .iter()
            .any(|hint| extension.eq_ignore_ascii_case(hint))
    })
}

/// Preserve upstream precedence; catalog order never determines detection.
pub(crate) fn select_file(
    path: &Path,
    platform: Option<Platform>,
    file: &mut File,
    size: u64,
) -> Result<FileSelection, HashError> {
    if platform.is_none()
        && path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("img"))
    {
        return Ok(FileSelection::GenericPrefix);
    }

    let magic = probe_magic(file, path)?;
    if magic == *b"\0PBP" {
        if platform.is_some_and(|platform| platform != Platform::PlayStationPortable) {
            return Err(HashError::new(
                ErrorKind::UnsupportedMedia,
                "PBP media requires platform psp",
            ));
        }
        return Ok(FileSelection::PspPbp);
    }

    if platform == Some(Platform::NintendoDs)
        || (platform.is_none() && has_hint(path, Platform::NintendoDs))
    {
        return Ok(FileSelection::NintendoDs);
    }

    let snes_hint = has_hint(path, Platform::SuperNintendo);
    let header = NesHeader::from_magic(magic);
    if platform == Some(Platform::NintendoEntertainmentSystem)
        || (platform.is_none()
            && ((header.is_some() && !snes_hint)
                || has_hint(path, Platform::NintendoEntertainmentSystem)))
    {
        return Ok(FileSelection::Nes { header });
    }

    if platform == Some(Platform::SuperNintendo)
        || (platform.is_none() && (snes_hint || snes::probe(file, size)?))
    {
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
