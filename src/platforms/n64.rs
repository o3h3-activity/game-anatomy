use std::fs::File;
use std::io::{Read, Seek};

use md5::{Digest, Md5};

use crate::serial::nintendo_game_code;
use crate::stream::MAX_INPUT_BYTES;
use crate::{ErrorKind, GameInfo, HashError, Platform};

/// Read size for the single streaming pass over the ROM.
const CHUNK_BYTES: usize = 64 * 1024;

// Chunks hold whole swapped words, and the identity cap falls on a chunk
// boundary, so only whole chunks are normalized and hashed.
const _: () = assert!(
    CHUNK_BYTES.is_multiple_of(4) && MAX_INPUT_BYTES.is_multiple_of(CHUNK_BYTES as u64),
    "N64 chunks must align with swapped words and the identity cap"
);

fn reverse_words<const N: usize>(chunk: &mut [u8]) {
    for word in chunk.as_chunks_mut::<N>().0 {
        word.reverse();
    }
}

fn disk_game_code(chunk: &[u8], chunk_start: u64) -> Option<String> {
    // SDK and MAME dumps store redundant Disk IDs in system blocks 14 and 15.
    const SYSTEM_BLOCK_BYTES: u64 = 0x4d08;

    [14, 15].into_iter().find_map(|block| {
        let block_start = block * SYSTEM_BLOCK_BYTES;
        let offset = block_start.checked_sub(chunk_start)? as usize;
        let code = chunk.get(offset..offset + 4)?;

        // D is a standalone disk; E is the disk half of an expandable game.
        if !matches!(code[0], b'D' | b'E') {
            return None;
        }

        nintendo_game_code(code)
    })
}

pub(crate) fn hash_n64(
    file: &mut File,
    size: u64,
    include_metadata: bool,
) -> Result<GameInfo, HashError> {
    if size == 0 {
        return Err(HashError::new(
            ErrorKind::TruncatedContent,
            "Nintendo 64 input has no byte-order marker",
        ));
    }

    file.rewind()
        .map_err(|error| HashError::io("cannot rewind Nintendo 64 input", error))?;

    let mut buffer = [0; CHUNK_BYTES];
    file.read_exact(&mut buffer[..1])
        .map_err(|error| HashError::io("cannot read Nintendo 64 byte-order marker", error))?;

    let is_disk = matches!(buffer[0], 0xe8 | 0x22);

    let word_bytes = match buffer[0] {
        0x80 | 0xe8 | 0x22 => 1, // Native cartridge or disk: no conversion.
        0x37 => 2,               // V64: byte-swapped pairs.
        0x40 => 4,               // N64: little-endian words.
        _ => {
            return Err(HashError::new(
                ErrorKind::MalformedMedia,
                "unrecognized Nintendo 64 byte-order marker",
            ));
        }
    };

    let identity_size = size.min(MAX_INPUT_BYTES);

    // Never swap in missing bytes from beyond the end of a malformed dump.
    if !identity_size.is_multiple_of(word_bytes) {
        return Err(HashError::new(
            ErrorKind::TruncatedContent,
            "Nintendo 64 identity ends in a partial byte-swapped word",
        ));
    }

    let mut md5 = Md5::new();
    let mut crc32 = include_metadata.then(crc32fast::Hasher::new);
    let mut serial = None;

    let scan_size = if include_metadata {
        size
    } else {
        identity_size
    };

    let mut position = 0;
    let mut filled = 1; // Keep the marker as the first byte of the first chunk.

    while position < scan_size {
        let count = (scan_size - position).min(buffer.len() as u64) as usize;
        let chunk = &mut buffer[..count];

        file.read_exact(&mut chunk[filled..])
            .map_err(|error| HashError::io("cannot read all selected Nintendo 64 bytes", error))?;
        filled = 0;

        if let Some(crc32) = &mut crc32 {
            crc32.update(chunk);
        }

        if position < identity_size {
            match word_bytes {
                2 => reverse_words::<2>(chunk),
                4 => reverse_words::<4>(chunk),
                _ => {}
            }

            // Cartridge codes use the normalized byte order, unlike the file CRC.
            if include_metadata && serial.is_none() {
                if is_disk {
                    serial = disk_game_code(chunk, position);
                } else if position == 0 {
                    serial = chunk.get(0x3b..0x3f).and_then(nintendo_game_code);
                }
            }

            md5.update(chunk);
        }

        position += count as u64;
    }

    Ok(GameInfo {
        file_crc32: crc32.map(|crc32| hex::encode(crc32.finalize().to_be_bytes())),
        ..Platform::Nintendo64.info(hex::encode(md5.finalize()), serial)
    })
}
