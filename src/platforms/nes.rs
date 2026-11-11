use std::fs::File;

use crate::stream::{MAX_INPUT_BYTES, hash_cartridge_file};
use crate::{GameInfo, HashError, Platform};

pub(crate) fn hash_nes(
    file: &mut File,
    file_size: u64,
    has_header: bool,
    include_crc32: bool,
) -> Result<GameInfo, HashError> {
    // Cap before stripping only the 16-byte NES/FDS header. Trainers, trailing
    // data, and even header-only inputs are hashed as-is, matching upstream.
    let size = file_size.min(MAX_INPUT_BYTES);
    let start = if size > 16 && has_header { 16 } else { 0 };

    hash_cartridge_file(
        file,
        Platform::NintendoEntertainmentSystem,
        "NES ROM",
        file_size,
        start..size,
        include_crc32,
    )
}
