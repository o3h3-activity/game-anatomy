use crate::media::TargetedIso;
use crate::platforms::playstation::{BootKey, hash_named_entry, system_cnf};
use crate::stream::MAX_INPUT_BYTES;
use crate::{ErrorKind, HashError, serial};

pub(crate) fn validate_ps2(iso: &mut TargetedIso<'_>) -> Result<bool, HashError> {
    Ok(system_cnf(iso)?.is_some_and(|cnf| cnf.boot_name(BootKey::Boot2).is_some()))
}

pub(crate) fn hash_ps2(
    iso: &mut TargetedIso<'_>,
    include_serial: bool,
) -> Result<(String, Option<String>), HashError> {
    let Some(cnf) = system_cnf(iso)? else {
        return Err(HashError::new(
            ErrorKind::MissingContent,
            "SYSTEM.CNF is unavailable",
        ));
    };

    let Some(target) = cnf.boot_target(BootKey::Boot2) else {
        return Err(HashError::new(
            ErrorKind::MissingContent,
            "SYSTEM.CNF has no resolvable BOOT2 target",
        ));
    };

    let Some(entry) = iso.find_file(&target.lookup_name)? else {
        return Err(HashError::new(
            ErrorKind::MissingContent,
            format!(
                "BOOT2 target {} does not resolve to a file",
                target.lookup_name
            ),
        ));
    };

    let selected = entry.size.min(MAX_INPUT_BYTES);
    let identity_md5 = hash_named_entry(iso, &target.identity_name, &entry, selected)?;

    let serial = include_serial
        .then(|| serial::console_serial(&target.lookup_name))
        .flatten();

    Ok((identity_md5, serial))
}
