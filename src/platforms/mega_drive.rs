use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

use crate::HashError;
use crate::serial::sega_product_number;

const SERIAL_OFFSET: usize = 0x180;
const SERIAL_BYTES: usize = 14;

pub(crate) fn serial(rom: &[u8]) -> Option<String> {
    let field = rom.get(SERIAL_OFFSET..SERIAL_OFFSET + SERIAL_BYTES)?;
    let has_sega_header = &rom[0x100..0x104] == b"SEGA";
    let has_product_prefix = matches!(&field[..3], b"GM " | b"AI " | b"OS " | b"BR ");

    if has_sega_header || has_product_prefix {
        return sega_product_number(field);
    }

    smd_serial(rom)
}

fn smd_serial(rom: &[u8]) -> Option<String> {
    // After the copier header, each 16 KiB block stores odd bytes first,
    // then even bytes. The "SEGA" signature at 0x100 splits into "EA" and "SG".
    let data = rom.get(512..)?;
    let (odd, even) = data.split_at_checked(8 * 1024)?;

    if &odd[0x80..0x82] != b"EA" || even.get(0x80..0x82)? != b"SG" {
        return None;
    }

    // Reassemble only the product field, leaving the hashed bytes untouched.
    let mut field = [0; SERIAL_BYTES];

    for (index, pair) in field.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let offset = SERIAL_OFFSET / 2 + index;
        *pair = [*even.get(offset)?, odd[offset]];
    }

    sega_product_number(&field)
}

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
