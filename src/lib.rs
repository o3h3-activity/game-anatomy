//! Offline RetroAchievements-compatible game hashes with automatic or explicit platform selection.
//!
//! Supports PlayStation, PlayStation 2, PlayStation Portable, Super Nintendo / Super
//! Famicom, NES / Famicom, Nintendo DS, Game Boy Advance, Game Boy Color, Game Boy,
//! Mega Drive / Genesis, Arcade, Nintendo 64, Wii, GameCube, Atari 2600, Sega
//! Saturn, Master System, and Game Gear.
//! The returned MD5 identifies platform-selected content or an arcade set name,
//! not necessarily the whole input file.
//!
//! The command-line interface accepts one path and an optional `--platform` selector.
//! Run `game-anatomy --help` for the catalog-derived list of selectors.
//!
//! # Python bindings
//!
//! For Steam Deck plugins, `make -C bindings/python` builds the standalone
//! `bindings/python/out/game_anatomy.abi3.so` extension for CPython 3.11+.
//! Maturin/pip packaging remains available as an alternative. Both expose
//! `generate_hash(path, *, platform=None)`,
//! which returns an MD5 string, and `game_info(path, *, platform=None)`, which
//! returns metadata. Both accept `str` and `PathLike` inputs. Invalid platform
//! selectors raise `ValueError`; hashing failures raise `RuntimeError`.
//!
//! `game_info` returns `platform`, `serial`, `identity_md5`, and
//! `retroachievements_platform_id`. It includes `file_crc32` only for platforms
//! whose hash metadata provides one, and `file_md5` (the lowercase MD5 of every
//! file byte, header included) only for a directly named, regular cartridge ROM
//! file of at most 16 MiB: any SNES ROM, or an iNES / NES 2.0 headered NES ROM
//! larger than its 16-byte header.
//! `serial` is `None` when no identifier is available. Unavailable checksum
//! keys are omitted.
//!
//! # Platform selection
//!
//! Automatic, case-insensitive `.img` inputs use rcheevos' unmodified file-prefix
//! hash of at most 64 MiB before content detection. They report an unknown platform.
//! Explicit platform selection bypasses this IMG fallback.
//!
//! Both automatic and explicit selection follow the first entry of an `.m3u`
//! playlist, resolving relative paths from each playlist's directory. An explicit
//! platform applies to the resolved file, regardless of its filename hints.
//!
//! [`generate_hash`] and [`game_info`] use media contents or console-specific
//! filename hints. Game Boy Advance `.gba`, Game Boy Color `.gbc`, Game Boy `.gb`,
//! Mega Drive / Genesis `.md`/`.gen`/`.smd`, Atari 2600 `.a26`, Master System
//! `.sms`, and Game Gear `.gg` hash the unmodified first 64 MiB (or the whole
//! file if smaller), including copier headers and any leading PBP signature.
//! `.bin` alone does not select a platform; use [`Platform::Atari2600`],
//! [`Platform::MasterSystem`], or [`Platform::GameGear`] for those dumps.
//! Nintendo DS `.nds`, NES `.nes`/`.fds`, and SNES
//! `.bs`/`.fig`/`.sfc`/`.smc`/`.swc` select their respective hashers.
//! Nintendo 64 `.z64`/`.v64`/`.n64`/`.ndd` use the ROM's first
//! byte, not the extension, to determine byte order. Arcade `.zip`/`.7z` hash
//! the name of an existing set, not the archive's bytes, prefixed by the FBNeo
//! subsystem folder the set lives in however its path is spelled. Arcade `.neo`
//! hashes the ROM payload after the Geolith header. GameCube and Wii support raw
//! disc images; Wii also supports WiiWare `.wad` files.
//! Sega Saturn hashes the first 512 user-data bytes of track 1, sector 0.
//! CUE/BIN and direct disc images need no ISO 9660 filesystem. Automatic
//! selection requires the Saturn signature; explicit [`Platform::SegaSaturn`]
//! also accepts the Sega CD signature used by the same RetroAchievements hasher.
//! On a hybrid disc, a hashable PS2 or PSP game precedes Saturn on ISO; PS1
//! or PS2 precedes Saturn on CUE/BIN. Small BIN files are identified by content
//! even when the RetroAchievements iterator would return a generic file hash.
//! Optical formats deliberately claim no ambiguous filename extensions. Explicit
//! selection overrides hints without auto-detection or fallback.

mod error;
mod hash;
mod input;
mod media;
mod platform;
mod platforms;
mod selection;
mod serial;
mod stream;

use std::path::Path;

pub use error::{ErrorKind, HashError};
pub use platform::{GameInfo, Platform};

/// Hash game content and return its platform, optional serial, and cartridge checksums.
///
/// [`GameInfo::serial`] comes from the selected game's boot data, header or title
/// metadata. An absent or unreadable serial does not prevent identity hashing.
/// Cartridge CRC32 metadata covers every byte of the resolved ROM file and is
/// present only where supported.
/// [`GameInfo::file_md5`] is present only for eligible standalone SNES and headered NES ROMs.
///
/// # Errors
///
/// Returns a typed [`HashError`] for unreadable, malformed, unsupported, ambiguous,
/// missing, or truncated input.
pub fn game_info(input: &Path) -> Result<GameInfo, HashError> {
    hash::game_info(input, None)
}

/// Compute a lowercase, 32-character RetroAchievements-compatible MD5.
///
/// Automatically selects a supported platform from content and platform-specific
/// filename hints. `.img` files use the generic prefix fallback and produce metadata
/// with no platform when queried through [`game_info`].
///
/// # Errors
///
/// Returns a typed [`HashError`] for unreadable, malformed, unsupported, ambiguous,
/// missing, or truncated input.
///
/// ```no_run
/// use game_anatomy::generate_hash;
/// use std::path::Path;
///
/// let md5 = generate_hash(Path::new("game.iso"))?;
/// println!("{md5}");
/// # Ok::<(), game_anatomy::HashError>(())
/// ```
pub fn generate_hash(input: &Path) -> Result<String, HashError> {
    hash::generate_hash(input, None)
}

/// Hash game content using an explicitly selected platform and return metadata.
///
/// Selection bypasses detection but not media parsing or selected-content
/// requirements. It never falls back to another platform or a generic file hash.
///
/// # Errors
///
/// Returns a typed [`HashError`] for unreadable, malformed, unsupported, missing,
/// or truncated input.
pub fn game_info_with_platform(input: &Path, platform: Platform) -> Result<GameInfo, HashError> {
    hash::game_info(input, Some(platform))
}

/// Compute a RetroAchievements-compatible MD5 using an explicitly selected platform.
///
/// Uses the same selection policy and errors as [`game_info_with_platform`], without
/// extracting optional serial metadata or computing optional whole-file CRC32 or MD5 values.
pub fn generate_hash_with_platform(input: &Path, platform: Platform) -> Result<String, HashError> {
    hash::generate_hash(input, Some(platform))
}
