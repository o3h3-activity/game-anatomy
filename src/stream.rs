use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;

use md5::{Digest, Md5};

use crate::{GameInfo, HashError, Platform, serial};

pub(crate) const MAX_INPUT_BYTES: u64 = 64 * 1024 * 1024;

/// Largest standalone cartridge ROM, header included, whose whole-file MD5 is reported.
pub(crate) const MAX_FILE_MD5_BYTES: u64 = 16 * 1024 * 1024;

/// Hashes the identity range and, when requested, the complete file in one pass.
///
/// Metadata includes the header even when excluded from the identity. Neo Geo
/// carts have no whole-file checksums, so still stop at the identity cap.
/// Whole-file MD5 is reported only when the read ends exactly at EOF.
pub(crate) fn hash_cartridge_file<R: Read + Seek>(
    file: &mut R,
    platform: Platform,
    label: &str,
    file_size: u64,
    identity_range: Range<u64>,
    include_metadata: bool,
    include_file_md5: bool,
) -> Result<GameInfo, HashError> {
    let include_crc32 = include_metadata && platform != Platform::Arcade;

    let (scope, mut position, end) = if include_crc32 || include_file_md5 {
        ("complete", 0, file_size)
    } else if include_metadata {
        ("selected", 0, identity_range.end)
    } else {
        ("selected", identity_range.start, identity_range.end)
    };

    let total = end - position;

    file.seek(SeekFrom::Start(position))
        .map_err(|error| HashError::io(format!("cannot seek {label}"), error))?;

    let mut md5 = Md5::new();
    let mut crc32 = include_crc32.then(crc32fast::Hasher::new);
    let mut file_md5 = include_file_md5.then(Md5::new);
    let mut serial = None;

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

        if include_metadata && serial.is_none() {
            serial = serial::cartridge_serial(platform, chunk, position, identity_range.start);
        }

        if let Some(crc32) = &mut crc32 {
            crc32.update(chunk);
        }

        if let Some(file_md5) = &mut file_md5 {
            file_md5.update(chunk);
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

    // Every byte of the stat size was observed; discard the digest unless EOF follows it.
    let file_md5 = file_md5
        .filter(|_| position == file_size && at_eof(file))
        .map(|file_md5| hex::encode(file_md5.finalize()));

    Ok(GameInfo {
        file_crc32: crc32.map(|crc32| hex::encode(crc32.finalize().to_be_bytes())),
        file_md5,
        ..platform.info(hex::encode(md5.finalize()), serial)
    })
}

/// Whether `file` has no byte at its current position; read failures confirm nothing.
fn at_eof(file: &mut impl Read) -> bool {
    matches!(file.read(&mut [0]), Ok(0))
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

#[cfg(test)]
mod tests {
    use std::io::{self, Cursor};

    use super::*;
    use crate::ErrorKind;

    /// Spans two read chunks so digests must accumulate across reads.
    const ROM_BYTES: usize = 64 * 1024 + 17;
    const HEADER_BYTES: usize = 16;

    fn rom() -> Vec<u8> {
        (0..=255).cycle().take(ROM_BYTES).collect()
    }

    fn md5_hex(bytes: &[u8]) -> String {
        hex::encode(Md5::digest(bytes))
    }

    fn hash(file: &mut (impl Read + Seek), file_size: u64) -> Result<GameInfo, HashError> {
        hash_cartridge_file(
            file,
            Platform::NintendoEntertainmentSystem,
            "test ROM",
            file_size,
            HEADER_BYTES as u64..file_size,
            true,
            true,
        )
    }

    /// Supplies its bytes, then fails instead of reporting EOF.
    struct UnconfirmedEof(Cursor<Vec<u8>>);

    impl Read for UnconfirmedEof {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if self.0.position() == self.0.get_ref().len() as u64 {
                return Err(io::Error::other("device removed"));
            }

            self.0.read(buffer)
        }
    }

    impl Seek for UnconfirmedEof {
        fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
            self.0.seek(position)
        }
    }

    #[test]
    fn file_md5_covers_every_byte_when_eof_follows_the_stat_size() {
        let bytes = rom();
        let info = hash(&mut Cursor::new(&bytes), bytes.len() as u64).unwrap();

        assert_eq!(info.file_md5, Some(md5_hex(&bytes)));
        assert_eq!(info.identity_md5, md5_hex(&bytes[HEADER_BYTES..]));
    }

    #[test]
    fn file_md5_is_discarded_when_the_file_grew_past_its_stat_size() {
        let bytes = rom();
        let stat_size = bytes.len() - 1;
        let info = hash(&mut Cursor::new(&bytes), stat_size as u64).unwrap();

        // Identity and CRC32 keep their stat-size semantics; only the file MD5 is withdrawn.
        assert_eq!(info.file_md5, None);
        assert_eq!(info.identity_md5, md5_hex(&bytes[HEADER_BYTES..stat_size]));
        assert!(info.file_crc32.is_some());
    }

    #[test]
    fn file_md5_is_discarded_when_eof_cannot_be_confirmed() {
        let bytes = rom();
        let mut file = UnconfirmedEof(Cursor::new(bytes.clone()));
        let info = hash(&mut file, bytes.len() as u64).unwrap();

        assert_eq!(info.file_md5, None);
        assert_eq!(info.identity_md5, md5_hex(&bytes[HEADER_BYTES..]));
    }

    #[test]
    fn short_reads_fail_complete_scans_without_a_file_md5() {
        let bytes = rom();
        let error = hash(&mut Cursor::new(&bytes), bytes.len() as u64 + 1).unwrap_err();

        assert_eq!(error.kind(), ErrorKind::TruncatedContent);
    }

    #[test]
    fn truncated_raw_roms_fail_both_hash_and_metadata_reads() {
        let bytes = rom();
        let size = bytes.len() as u64 + 1;
        for platform in [
            Platform::Atari2600,
            Platform::MasterSystem,
            Platform::GameGear,
        ] {
            for include_crc32 in [false, true] {
                let error = hash_cartridge_file(
                    &mut Cursor::new(&bytes),
                    platform,
                    platform.display_name(),
                    size,
                    0..size,
                    include_crc32,
                    false,
                )
                .unwrap_err();
                assert_eq!(error.kind(), ErrorKind::TruncatedContent);
            }
        }
    }

    #[test]
    fn file_md5_is_not_computed_unless_requested() {
        let bytes = rom();
        let size = bytes.len() as u64;
        let info = hash_cartridge_file(
            &mut Cursor::new(&bytes),
            Platform::NintendoEntertainmentSystem,
            "test ROM",
            size,
            HEADER_BYTES as u64..size,
            true,
            false,
        )
        .unwrap();

        assert_eq!(info.file_md5, None);
        assert!(info.file_crc32.is_some());
    }
}
