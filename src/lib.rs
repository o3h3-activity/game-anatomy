//! Offline RetroAchievements-compatible game hashes with automatic or explicit platform selection.
//!
//! Supports PlayStation, PlayStation 2, and PlayStation Portable media. The
//! returned MD5 identifies selected game content, not the complete image file.
//! Streaming MD5 uses RustCrypto's `md-5` crate; lowercase encoding uses `hex`.
//! MD5 is required for compatibility, not cryptographic integrity.
//!
//! The CLI accepts one file path and an optional `--platform ps1|ps2|psp`:
//!
//! ```text
//! cargo run --quiet -- "games/Tokyo Xtreme Racer 3.ISO"
//! ```
//!
//! Successful output is only the lowercase MD5 followed by a newline. Errors
//! go to stderr with a nonzero exit status and no hash on stdout.
//! Supply an ISO, BIN, MDF, CUE sheet, PSP PBP, or M3U playlist; for MDS/MDF pairs,
//! use the MDF. Playlists select the first referenced disc, not the playlist text.
//!
//! # Python bindings
//!
//! Build the Linux extension with `make -C bindings/python`. The default target
//! is `x86_64-unknown-linux-gnu` (override with `TARGET=...`); the output is
//! `bindings/python/out/game_anatomy.abi3.so`, compatible with CPython 3.10+.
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
//! - `platform`: detected or explicitly selected slug (`ps1`, `ps2`, or `psp`).
//! - `serial`: raw boot filename or PSP `DISC_ID` text; `None` if unavailable.
//!   Case, punctuation, and text whitespace are preserved; no normalization or
//!   serial-format validation is performed.
//! - `identity_md5`: lowercase, 32-character RetroAchievements-compatible MD5.
//! - `retroachievements_platform_id`: console ID (PS1 = 12, PS2 = 21, PSP = 41),
//!   as defined in [rcheevos](https://github.com/RetroAchievements/rcheevos/blob/master/include/rc_consoles.h).
//!
//! Hashing failures raise `RuntimeError`. The Rust [`generate_hash`] API and
//! CLI remain hash-only; Rust callers can use [`game_info`] for metadata.
//!
//! # Platform selection
//!
//! [`generate_hash`] and [`game_info`] auto-detect from contents, never from an
//! ambiguous `.bin`, `.rom`, or `.zip` extension. Use [`generate_hash_with_platform`]
//! or [`game_info_with_platform`] when the platform is known but identifying
//! evidence is absent or ambiguous. Explicit selection chooses the hasher without
//! auto-detection or fallback; it still requires that hasher's media and content.
//! Only the three implemented platforms are selectable. Generic ROM hashing and
//! ZIP extraction are not supported.

mod hash;
mod serial;

use std::fmt;
use std::path::Path;

/// An input, format, detection, or selected-content read failure.
#[derive(Debug)]
pub struct HashError {
    message: String,
}

impl HashError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for HashError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for HashError {}

impl From<String> for HashError {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

/// An implemented platform-specific hash algorithm.
///
/// String selectors use the exact slugs `ps1`, `ps2`, and `psp`. Unknown or
/// unimplemented platforms are rejected rather than treated as generic MD5.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// PlayStation (RetroAchievements console ID 12).
    PlayStation,
    /// PlayStation 2 (RetroAchievements console ID 21).
    PlayStation2,
    /// PlayStation Portable (RetroAchievements console ID 41).
    PlayStationPortable,
}

impl std::str::FromStr for Platform {
    type Err = HashError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "ps1" => Ok(Self::PlayStation),
            "ps2" => Ok(Self::PlayStation2),
            "psp" => Ok(Self::PlayStationPortable),
            _ => Err(HashError::new(format!(
                "unsupported platform {value:?}; supported platforms: ps1, ps2, psp"
            ))),
        }
    }
}

/// Game metadata and its RetroAchievements-compatible identity hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameInfo {
    /// Platform slug: `ps1`, `ps2`, or `psp`.
    pub platform: &'static str,
    /// Raw boot filename or PSP `DISC_ID` text, without normalization.
    pub serial: Option<String>,
    /// Lowercase, 32-character MD5 of the platform-selected identity content.
    pub identity_md5: String,
    /// RetroAchievements console ID: PS1 = 12, PS2 = 21, PSP = 41.
    pub retroachievements_platform_id: u32,
}

/// Hash game content and return its detected platform and optional serial.
///
/// Console serials come from the resolved boot executable; PSP serials come
/// from `DISC_ID` in PARAM.SFO (inside the ISO or PBP). Missing or malformed
/// serial metadata yields `None` without preventing identity hashing.
/// M3U inputs return metadata from the first referenced disc.
///
/// # Errors
///
/// Returns the same input, detection, and content errors as [`generate_hash`].
pub fn game_info(input: &Path) -> Result<GameInfo, HashError> {
    hash::game_info(input, None)
}

/// Compute a lowercase, 32-character RetroAchievements-compatible MD5.
///
/// Automatically detects PlayStation, PlayStation 2, or PSP from media contents.
/// Reads only filesystem metadata and content selected by the platform's hash
/// algorithm. Does not scan physical sectors, build reports, extract serials,
/// calculate full-image integrity hashes, or access the network.
/// M3U playlists resolve their first disc before detection and hashing, relative
/// to the playlist's directory. Matches upstream's 1023-byte scan window,
/// comment skipping, and trailing-whitespace trimming. Later entries are ignored.
///
/// # Errors
///
/// Returns an error for unreadable or unsupported media, ambiguous detection,
/// empty/cyclic playlists, or missing/truncated selected content.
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
/// Resolves M3U playlists before applying the selected hasher to the first disc.
/// The platform is caller-supplied, not detected or verified as a console identity.
/// Selection bypasses detection, including ambiguous evidence, but does not bypass
/// media parsing or selected-content requirements. Never falls back to another
/// platform or whole-file MD5.
///
/// # Errors
///
/// Returns an error for unreadable or unsupported media, empty/cyclic playlists,
/// or missing/truncated content required by the selected algorithm. PBP inputs
/// require [`Platform::PlayStationPortable`].
pub fn game_info_with_platform(input: &Path, platform: Platform) -> Result<GameInfo, HashError> {
    hash::game_info(input, Some(platform))
}

/// Compute a RetroAchievements-compatible MD5 using an explicitly selected platform.
///
/// Uses the same selection policy and errors as [`game_info_with_platform`],
/// without extracting serial metadata.
pub fn generate_hash_with_platform(input: &Path, platform: Platform) -> Result<String, HashError> {
    hash::generate_hash(input, Some(platform))
}
