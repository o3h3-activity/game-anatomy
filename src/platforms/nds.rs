use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

use md5::{Digest, Md5};

use crate::stream::hash_file_crc32;
use crate::{ErrorKind, GameInfo, HashError, Platform};

pub(crate) fn hash_nds(
    file: &mut File,
    file_size: u64,
    include_metadata: bool,
) -> Result<GameInfo, HashError> {
    const BANNER_SIZE: usize = 0xa00;

    file.rewind()
        .map_err(|error| HashError::io("cannot rewind Nintendo DS ROM", error))?;

    let mut header = [0; 512];
    file.read_exact(&mut header)
        .map_err(|error| HashError::io("cannot read Nintendo DS header", error))?;

    let start = if header[..4] == [0x2e, 0, 0, 0xea] && header[0xb0..0xb4] == [0x44, 0x46, 0x96, 0]
    {
        // SuperCard offsets are relative to the ROM after its 512-byte wrapper.
        file.read_exact(&mut header).map_err(|error| {
            HashError::io(
                "cannot read Nintendo DS header after SuperCard wrapper",
                error,
            )
        })?;

        512
    } else {
        0
    };

    let word = |index| {
        u64::from(u32::from_le_bytes(
            header[index..index + 4].try_into().unwrap(),
        ))
    };

    let arm9_offset = word(0x20);
    let arm9_size = word(0x2c);
    let arm7_offset = word(0x30);
    let arm7_size = word(0x3c);
    let banner_offset = word(0x68);

    if arm9_size + arm7_size > 16 * 1024 * 1024 {
        return Err(HashError::new(
            ErrorKind::LimitExceeded,
            "Nintendo DS ARM9 and ARM7 code sizes exceed 16 MiB",
        ));
    }

    let mut md5 = Md5::new();
    md5.update(&header[..0x160]);

    let mut buffer = [0; 64 * 1024];

    for (offset, size, name) in [
        (arm9_offset, arm9_size, "ARM9"),
        (arm7_offset, arm7_size, "ARM7"),
    ] {
        file.seek(SeekFrom::Start(start + offset))
            .map_err(|error| HashError::io(format!("cannot seek Nintendo DS {name}"), error))?;

        let mut remaining = size;

        while remaining != 0 {
            let wanted = remaining.min(buffer.len() as u64) as usize;

            file.read_exact(&mut buffer[..wanted]).map_err(|error| {
                HashError::io(
                    format!("cannot supply all {size} selected Nintendo DS {name} bytes"),
                    error,
                )
            })?;

            md5.update(&buffer[..wanted]);
            remaining -= wanted as u64;
        }
    }

    // Upstream hashes a fixed banner prefix, zero-padding short homebrew banners.
    file.seek(SeekFrom::Start(start + banner_offset))
        .map_err(|error| HashError::io("cannot seek Nintendo DS banner", error))?;

    buffer[..BANNER_SIZE].fill(0);
    let mut filled = 0;

    while filled < BANNER_SIZE {
        let count = file
            .read(&mut buffer[filled..BANNER_SIZE])
            .map_err(|error| HashError::io("cannot read Nintendo DS banner", error))?;

        if count == 0 {
            break;
        }

        filled += count;
    }

    md5.update(&buffer[..BANNER_SIZE]);

    let (file_crc32, serial) = if include_metadata {
        // The CRC covers the wrapper too, but the game code belongs to the inner header.
        let crc32 = hash_file_crc32(file, file_size, &mut buffer, "Nintendo DS ROM")?;
        let game_code = crate::serial::nintendo_game_code(&header[0x0c..0x10]);

        (Some(crc32), game_code)
    } else {
        (None, None)
    };

    Ok(GameInfo {
        file_crc32,
        ..Platform::NintendoDs.info(hex::encode(md5.finalize()), serial)
    })
}
