use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

use crate::stream::{MAX_FILE_MD5_BYTES, MAX_INPUT_BYTES, hash_cartridge_file};
use crate::{ErrorKind, GameInfo, HashError, Platform};

fn payload_range(file_size: u64) -> std::ops::Range<u64> {
    // Cap BEFORE recognizing the 512-byte copier header, matching upstream.
    let size = file_size.min(MAX_INPUT_BYTES);
    let start = if size % 0x2000 == 512 { 512 } else { 0 };
    start..size
}

pub(crate) fn probe(file: &mut File, file_size: u64) -> Result<bool, HashError> {
    let range = payload_range(file_size);
    has_snes_header(file, range.start, range.end - range.start)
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
            .map_err(|error| HashError::io("cannot read SNES header", error))?;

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

/// Hashes a SNES input; `standalone` marks a directly named regular file.
///
/// With metadata, a standalone ROM within `MAX_FILE_MD5_BYTES` also reports the
/// MD5 of every file byte, copier header included. Playlist entries never compute it.
pub(crate) fn hash_snes(
    file: &mut File,
    file_size: u64,
    include_metadata: bool,
    standalone: bool,
) -> Result<GameInfo, HashError> {
    let range = payload_range(file_size);

    if range.is_empty() {
        return Err(HashError::new(
            ErrorKind::MissingContent,
            "SNES ROM has no cartridge payload",
        ));
    }
    let include_file_md5 = include_metadata && standalone && file_size <= MAX_FILE_MD5_BYTES;

    hash_cartridge_file(
        file,
        Platform::SuperNintendo,
        "SNES ROM",
        file_size,
        range,
        include_metadata,
        include_file_md5,
    )
}
