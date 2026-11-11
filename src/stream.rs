use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;

use md5::{Digest, Md5};

use crate::{GameInfo, HashError, Platform};

pub(crate) const MAX_INPUT_BYTES: u64 = 64 * 1024 * 1024;
/// Hashes the identity range and, when requested, the complete file in one pass.
pub(crate) fn hash_cartridge_file(
    file: &mut File,
    platform: Platform,
    label: &str,
    file_size: u64,
    identity_range: Range<u64>,
    include_crc32: bool,
) -> Result<GameInfo, HashError> {
    let (scope, mut position, end) = if include_crc32 {
        ("complete", 0, file_size)
    } else {
        ("selected", identity_range.start, identity_range.end)
    };
    let total = end - position;

    file.seek(SeekFrom::Start(position))
        .map_err(|error| HashError::io(format!("cannot seek {label}"), error))?;

    let mut md5 = Md5::new();
    let mut crc32 = include_crc32.then(crc32fast::Hasher::new);
    let mut buffer = [0; 64 * 1024];

    while position < end {
        let wanted = (end - position).min(buffer.len() as u64) as usize;

        file.read_exact(&mut buffer[..wanted]).map_err(|error| {
            HashError::io(
                format!("cannot supply all {total} {scope} {label} bytes"),
                error,
            )
        })?;

        let chunk = &buffer[..wanted];

        if let Some(crc32) = &mut crc32 {
            crc32.update(chunk);
        }

        // Clip the identity range to this chunk; headers and over-cap bytes fall outside it.
        let chunk_len = wanted as u64;
        let identity_start = identity_range.start.saturating_sub(position).min(chunk_len) as usize;
        let identity_end = identity_range.end.saturating_sub(position).min(chunk_len) as usize;

        if identity_start < identity_end {
            md5.update(&chunk[identity_start..identity_end]);
        }

        position += chunk_len;
    }

    Ok(GameInfo {
        file_crc32: crc32.map(|crc32| hex::encode(crc32.finalize().to_be_bytes())),
        ..platform.info(hex::encode(md5.finalize()), None)
    })
}

/// Computes the IEEE CRC32 of every byte in `file`, reusing `buffer` for reads.
pub(crate) fn hash_file_crc32(
    file: &mut File,
    size: u64,
    buffer: &mut [u8],
    label: &str,
) -> Result<String, HashError> {
    file.rewind()
        .map_err(|error| HashError::io(format!("cannot rewind {label} for CRC32"), error))?;

    let mut crc32 = crc32fast::Hasher::new();
    let mut remaining = size;

    while remaining != 0 {
        let wanted = remaining.min(buffer.len() as u64) as usize;

        file.read_exact(&mut buffer[..wanted]).map_err(|error| {
            HashError::io(
                format!("cannot supply all {size} {label} bytes for CRC32"),
                error,
            )
        })?;

        crc32.update(&buffer[..wanted]);
        remaining -= wanted as u64;
    }

    Ok(hex::encode(crc32.finalize().to_be_bytes()))
}

pub(crate) fn hash_file_prefix(file: &mut File, size: u64) -> Result<String, HashError> {
    file.rewind()
        .map_err(|error| HashError::io("cannot rewind input", error))?;
    let selected = size.min(MAX_INPUT_BYTES);

    let mut md5 = Md5::new();
    let mut remaining = selected;
    let mut buffer = [0; 64 * 1024];

    while remaining != 0 {
        let wanted = remaining.min(buffer.len() as u64) as usize;

        file.read_exact(&mut buffer[..wanted]).map_err(|error| {
            HashError::io(
                format!("cannot supply all {selected} selected input-prefix bytes"),
                error,
            )
        })?;

        md5.update(&buffer[..wanted]);
        remaining -= wanted as u64;
    }

    Ok(hex::encode(md5.finalize()))
}
