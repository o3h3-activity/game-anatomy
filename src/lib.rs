//! Offline RetroAchievements-compatible game hashes with automatic or explicit platform selection.
//!
//! Supports PlayStation, PlayStation 2, PlayStation Portable, Super Nintendo / Super
//! Famicom, NES / Famicom, and Nintendo DS. The returned MD5 identifies
//! platform-selected content, not necessarily the whole input file.
//!
//! The command-line interface accepts one path and an optional `--platform` selector.
//! Run `game-anatomy --help` for the catalog-derived list of selectors.
//!
//! # Python bindings
//!
//! Build the Linux extension with `make -C bindings/python`. The default target
//! is `x86_64-unknown-linux-gnu` (override with `TARGET=...`); the output is
//! `bindings/python/out/game_anatomy.abi3.so`, compatible with CPython 3.11+.
//! Add that directory to `PYTHONPATH` before importing:
//!
//! ```python
//! from pathlib import Path
//! from game_anatomy import generate_hash
//!
//! info = generate_hash(Path("game.iso"))  # str paths also work
//! md5 = info["identity_md5"]
//! ```
//! Use `generate_hash(path, platform="ps2")` to explicitly select a hasher.
//! The keyword-only `platform` defaults to `None` (auto-detect). Unsupported
//! selectors raise `ValueError`; hashing failures raise `RuntimeError`.
//!
//! The binding releases the GIL while hashing and returns a dictionary:
//!
//! - `platform`: detected or selected slug (`ps1`, `ps2`, `psp`, `snes`, `nes`, or `nds`);
//!   `unknown` for the automatic IMG fallback, which does not identify a console.
//! - `serial`: raw boot filename or PSP `DISC_ID` text; `None` for cartridges or if unavailable.
//!   Case, punctuation, and text whitespace are preserved; no normalization or
//!   serial-format validation is performed.
//! - `identity_md5`: lowercase, 32-character RetroAchievements-compatible MD5.
//! - `file_crc32`: present only for NES/Famicom (including FDS), SNES, and Nintendo DS.
//!   Lowercase, 8-character IEEE CRC32 of every byte in the resolved ROM file,
//!   including headers, wrappers, and padding stored in the file (not the zero-padding
//!   added to the identity hash), with no size cap. Independent of `identity_md5`;
//!   omitted for other platforms.
//! - `retroachievements_platform_id`: console ID (PS1 = 12, PS2 = 21, PSP = 41,
//!   SNES = 3, NES = 7, Nintendo DS = 18, unknown IMG = 0),
//!   as defined in [rcheevos](https://github.com/RetroAchievements/rcheevos/blob/master/include/rc_consoles.h).
//!
//! Hashing failures raise `RuntimeError`. The Rust [`generate_hash`] API and
//! CLI remain hash-only; Rust callers can use [`game_info`] for metadata.
//!
//! # Platform selection
//!
//! Automatic, case-insensitive `.img` inputs use rcheevos' unmodified file-prefix
//! hash of at most 64 MiB before content detection. They report an unknown platform.
//! Explicit platform selection bypasses this IMG fallback.
//!
//! [`generate_hash`] and [`game_info`] use media contents or console-specific
//! filename hints. Nintendo DS `.nds`, NES `.nes`/`.fds`, and SNES
//! `.bs`/`.fig`/`.sfc`/`.smc`/`.swc` hints select their respective hashers. Optical
//! formats deliberately claim no ambiguous filename extensions. Explicit selection
//! overrides hints without auto-detection or fallback.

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

/// Hash game content and return its platform, optional serial, and cartridge CRC32.
///
/// PlayStation serials come from the resolved boot executable; PSP serials come
/// from `DISC_ID` in PARAM.SFO. Missing serial metadata leaves [`GameInfo::serial`]
/// as `None` without preventing identity hashing. Cartridge CRC32 metadata covers
/// every byte of the resolved ROM file and is present only where supported.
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
/// extracting optional serial metadata or computing optional whole-file CRC32 values.
pub fn generate_hash_with_platform(input: &Path, platform: Platform) -> Result<String, HashError> {
    hash::generate_hash(input, Some(platform))
}
