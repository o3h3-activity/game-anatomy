use std::fs::File;

use iso9660::DirEntry;
use md5::{Digest, Md5};

use crate::media::TargetedIso;
use crate::stream::{MAX_INPUT_BYTES, hash_file_prefix};
use crate::{ErrorKind, GameInfo, HashError, Platform, serial};

pub(crate) fn validate_psp(iso: &mut TargetedIso<'_>) -> Result<bool, HashError> {
    Ok(iso.find_file("PSP_GAME/PARAM.SFO")?.is_some()
        && iso.find_file("PSP_GAME/SYSDIR/EBOOT.BIN")?.is_some())
}

pub(crate) fn hash_pbp(
    file: &mut File,
    size: u64,
    include_serial: bool,
) -> Result<GameInfo, HashError> {
    let identity_md5 = hash_file_prefix(file, size)?;
    let serial = include_serial
        .then(|| serial::pbp_serial(file, size))
        .flatten();

    Ok(Platform::PlayStationPortable.info(identity_md5, serial))
}

pub(crate) fn hash_iso(
    iso: &mut TargetedIso<'_>,
    include_serial: bool,
) -> Result<(String, Option<String>), HashError> {
    let identity_md5 = hash_psp_iso(iso)?;
    let serial = include_serial.then(|| psp_serial(iso)).flatten();

    Ok((identity_md5, serial))
}

fn hash_psp_iso(iso: &mut TargetedIso<'_>) -> Result<String, HashError> {
    let Some(param) = iso.find_file("PSP_GAME/PARAM.SFO")? else {
        return Err(HashError::new(
            ErrorKind::MissingContent,
            "PSP_GAME/PARAM.SFO is unavailable",
        ));
    };

    let Some(eboot) = iso.find_file("PSP_GAME/SYSDIR/EBOOT.BIN")? else {
        return Err(HashError::new(
            ErrorKind::MissingContent,
            "PSP_GAME/SYSDIR/EBOOT.BIN is unavailable",
        ));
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
    let length = param.size.min(MAX_INPUT_BYTES);

    serial::sfo_serial(length, |offset, buffer| {
        iso.read_entry_at(&param, offset, buffer)
    })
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
            HashError::io(format!("cannot supply all selected {label} bytes"), error)
        })?;

    Ok(())
}
