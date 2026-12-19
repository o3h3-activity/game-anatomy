use crate::media::TargetedIso;
use crate::platforms::playstation::{BootKey, hash_named_entry, system_cnf};
use crate::stream::MAX_INPUT_BYTES;
use crate::{ErrorKind, HashError, serial};

/// rcheevos compares only the first seven bytes of the `PS-X EXE` marker.
const PSX_EXE_MARKER: &[u8] = b"PS-X EX";
/// The PS-X EXE header (one sector) precedes the size-declared body.
const PSX_EXE_HEADER_BYTES: u32 = 2048;

pub(crate) fn validate_ps1(iso: &mut TargetedIso<'_>) -> Result<bool, HashError> {
    if let Some(cnf) = system_cnf(iso)?
        && cnf.boot_name(BootKey::Boot).is_some()
    {
        return Ok(true);
    }

    let Some(entry) = iso.find_file("PSX.EXE")? else {
        return Ok(false);
    };

    Ok(read_header(iso, &entry)?.starts_with(PSX_EXE_MARKER))
}

/// The first 32 bytes of the executable's first sector. Like rcheevos, this
/// reads the whole sector even when the declared file is shorter.
fn read_header(
    iso: &mut TargetedIso<'_>,
    entry: &iso9660::DirEntry,
) -> Result<[u8; 32], HashError> {
    let sector = iso
        .read_first_sector(entry)
        .map_err(|error| HashError::io(format!("cannot read {}", entry.name), error))?;

    let mut header = [0; 32];
    header.copy_from_slice(&sector[..32]);

    Ok(header)
}

pub(crate) fn hash_ps1(
    iso: &mut TargetedIso<'_>,
    include_serial: bool,
) -> Result<(String, Option<String>), HashError> {
    let boot_target = match system_cnf(iso)?.and_then(|cnf| cnf.boot_target(BootKey::Boot)) {
        Some(target) => iso
            .find_file(&target.lookup_name)?
            .map(|entry| (target.identity_name, entry, true)),
        None => None,
    };

    let target = match boot_target {
        Some(target) => Some(target),
        None => iso
            .find_file("PSX.EXE")?
            .map(|entry| (b"PSX.EXE".to_vec(), entry, false)),
    };

    let Some((identity_name, entry, from_boot)) = target else {
        return Err(HashError::new(
            ErrorKind::MissingContent,
            "could not resolve the BOOT target or root PSX.EXE",
        ));
    };

    let header = read_header(iso, &entry)?;

    let selected = if header.starts_with(PSX_EXE_MARKER) {
        // rcheevos adds the header size in 32-bit arithmetic.
        u64::from(
            u32::from_le_bytes([header[0x1c], header[0x1d], header[0x1e], header[0x1f]])
                .wrapping_add(PSX_EXE_HEADER_BYTES),
        )
    } else {
        entry.size
    }
    .min(MAX_INPUT_BYTES);

    let identity_md5 = hash_named_entry(iso, &identity_name, &entry, selected)?;

    let serial = (include_serial && from_boot)
        .then(|| serial::console_serial(&String::from_utf8_lossy(&identity_name)))
        .flatten();

    Ok((identity_md5, serial))
}
