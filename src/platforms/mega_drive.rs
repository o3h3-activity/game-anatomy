use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

use crate::HashError;

/// BIN is shared with optical tracks. Require the cartridge's system name,
/// not merely the `SEGA` prefix also used by other Sega platforms.
pub(crate) fn probe(file: &mut File, size: u64) -> Result<bool, HashError> {
    const SYSTEM_OFFSET: u64 = 0x100;

    let mut system = [0; 16];

    if size < SYSTEM_OFFSET + system.len() as u64 {
        return Ok(false);
    }

    file.seek(SeekFrom::Start(SYSTEM_OFFSET))
        .and_then(|_| file.read_exact(&mut system))
        .map_err(|error| HashError::io("cannot read Mega Drive system name", error))?;

    Ok(system.starts_with(b"SEGA MEGA DRIVE")
        || system.starts_with(b"SEGA MEGADRIVE")
        || system.starts_with(b"SEGA GENESIS"))
}
