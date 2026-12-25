use std::fs::File;
use std::ops::RangeInclusive;

use crate::stream::{MAX_FILE_MD5_BYTES, MAX_INPUT_BYTES, hash_cartridge_file};
use crate::{GameInfo, HashError, Platform};

/// Size of the iNES / NES 2.0 and FDS headers removed from the identity hash.
const HEADER_BYTES: u64 = 16;
/// File sizes eligible for whole-file MD5: a complete header plus payload, up to the cap.
const FILE_MD5_SIZES: RangeInclusive<u64> = HEADER_BYTES + 1..=MAX_FILE_MD5_BYTES;

/// Header magic recognized at byte 0 of an NES or Famicom Disk System input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NesHeader {
    /// `NES\x1a`: an iNES or NES 2.0 cartridge dump.
    Cartridge,
    /// `FDS\x1a`: a fwNES Famicom Disk System disk image.
    DiskSystem,
}

impl NesHeader {
    pub(crate) fn from_magic(magic: [u8; 4]) -> Option<Self> {
        match &magic {
            b"NES\x1a" => Some(Self::Cartridge),
            b"FDS\x1a" => Some(Self::DiskSystem),
            _ => None,
        }
    }
}

pub(crate) fn fds_serial(rom: &[u8]) -> Option<String> {
    // A raw disk side starts directly with the disk info block. Only fwNES
    // dumps have a separate 16-byte container header.
    let side = if rom.starts_with(b"FDS\x1a") {
        rom.get(HEADER_BYTES as usize..)?
    } else {
        rom
    };

    if !side.starts_with(b"\x01*NINTENDO-HVC*") {
        return None;
    }

    // The licensee precedes the three-letter game code; the type follows it.
    crate::serial::nintendo_game_code(side.get(0x10..0x13)?)
}

/// Hashes an NES input; `standalone` marks a directly named regular file.
///
/// With metadata, a standalone headered cartridge dump within
/// `MAX_FILE_MD5_BYTES` also reports the MD5 of every file byte. Disk System
/// images, headerless or oversized inputs, and playlist entries never compute it.
pub(crate) fn hash_nes(
    file: &mut File,
    file_size: u64,
    header: Option<NesHeader>,
    include_metadata: bool,
    standalone: bool,
) -> Result<GameInfo, HashError> {
    // Cap before stripping only the 16-byte NES/FDS header. Trainers, trailing
    // data, and even header-only inputs are hashed as-is, matching upstream.
    let size = file_size.min(MAX_INPUT_BYTES);
    let start = if size > HEADER_BYTES && header.is_some() {
        HEADER_BYTES
    } else {
        0
    };

    let include_file_md5 = include_metadata
        && standalone
        && header == Some(NesHeader::Cartridge)
        && FILE_MD5_SIZES.contains(&file_size);

    hash_cartridge_file(
        file,
        Platform::NintendoEntertainmentSystem,
        "NES ROM",
        file_size,
        start..size,
        include_metadata,
        include_file_md5,
    )
}
