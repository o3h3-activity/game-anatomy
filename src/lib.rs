//! Offline RetroAchievements-compatible game hashes with automatic or explicit platform selection.
//!
//! Supports PlayStation, PlayStation 2, PSP, Super Nintendo / Super Famicom,
//! and NES / Famicom. The returned MD5 identifies platform-selected content;
//! cartridge ROMs omit platform-specific headers when present.
//! Streaming MD5 uses RustCrypto's `md-5` crate; lowercase encoding uses `hex`.
//! MD5 is required for compatibility, not cryptographic integrity.
//!
//! The CLI accepts one file path and an optional `--platform ps1|ps2|psp|snes|nes`:
//!
//! ```text
//! cargo run --quiet -- "games/Tokyo Xtreme Racer 3.ISO"
//! ```
//!
//! Successful output is only the lowercase MD5 followed by a newline. Errors
//! go to stderr with a nonzero exit status and no hash on stdout.
//! Supply an ISO, BIN, MDF, CUE sheet, PSP PBP, raw SNES/NES ROM, or M3U playlist;
//! for MDS/MDF pairs, use the MDF. Playlists select the first referenced game,
//! not the playlist text.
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
//! - `platform`: detected or selected slug (`ps1`, `ps2`, `psp`, `snes`, or `nes`).
//! - `serial`: raw boot filename or PSP `DISC_ID` text; `None` for cartridges or if unavailable.
//!   Case, punctuation, and text whitespace are preserved; no normalization or
//!   serial-format validation is performed.
//! - `identity_md5`: lowercase, 32-character RetroAchievements-compatible MD5.
//! - `retroachievements_platform_id`: console ID (PS1 = 12, PS2 = 21, PSP = 41, SNES = 3, NES = 7),
//!   as defined in [rcheevos](https://github.com/RetroAchievements/rcheevos/blob/master/include/rc_consoles.h).
//!
//! Hashing failures raise `RuntimeError`. The Rust [`generate_hash`] API and
//! CLI remain hash-only; Rust callers can use [`game_info`] for metadata.
//!
//! # Platform selection
//!
//! [`generate_hash`] and [`game_info`] use media contents or console-specific filename
//! hints. Case-insensitive `.nes`/`.fds` select NES; `.bs`/`.fig`/`.sfc`/`.smc`/`.swc`
//! select SNES, without validating internal cartridge metadata. Without a SNES hint,
//! NES/FDS header magic selects NES; recognized PBP magic always selects PSP.
//! Ambiguous `.bin`, `.rom`, and `.zip` extensions never select a console.
//! SNES content detection checks internal LoROM, HiROM, ExLoROM, or ExHiROM headers.
//! Use [`generate_hash_with_platform`] or [`game_info_with_platform`] when the
//! platform is known but identifying evidence and filename hints are absent.
//! Explicit selection overrides filename hints without auto-detection or fallback;
//! it still requires that hasher's media and content. Only implemented platforms
//! are selectable. Generic ROM hashing and ZIP extraction are unsupported.
//! The SNES hasher caps input at 64 MiB, then skips a 512-byte copier header if
//! the selected size modulo 8192 is 512. It performs no deinterleaving or byte swapping.
//! The NES hasher also caps input at 64 MiB before removing a 16-byte NES/FDS header,
//! and removes it only when more than 16 bytes are present. iNES and NES 2.0 use
//! the same algorithm: trainers and trailing data remain, declared sizes are ignored.
//! Empty and header-only NES inputs are hashed as-is, matching rcheevos.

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
/// String selectors use the exact slugs `ps1`, `ps2`, `psp`, `snes`, and `nes`. Unknown or
/// unimplemented platforms are rejected rather than treated as generic MD5.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// PlayStation (RetroAchievements console ID 12).
    PlayStation,

    /// PlayStation 2 (RetroAchievements console ID 21).
    PlayStation2,

    /// PlayStation Portable (RetroAchievements console ID 41).
    PlayStationPortable,

    /// Super Nintendo / Super Famicom (RetroAchievements console ID 3).
    SuperNintendo,

    /// Nintendo Entertainment System / Famicom (RetroAchievements console ID 7).
    NintendoEntertainmentSystem,
}

impl std::str::FromStr for Platform {
    type Err = HashError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "ps1" => Ok(Self::PlayStation),
            "ps2" => Ok(Self::PlayStation2),
            "psp" => Ok(Self::PlayStationPortable),
            "snes" => Ok(Self::SuperNintendo),
            "nes" => Ok(Self::NintendoEntertainmentSystem),
            _ => Err(HashError::new(format!(
                "unsupported platform {value:?}; supported platforms: ps1, ps2, psp, snes, nes"
            ))),
        }
    }
}

/// Game metadata and its RetroAchievements-compatible identity hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameInfo {
    /// Platform slug: `ps1`, `ps2`, `psp`, `snes`, or `nes`.
    pub platform: &'static str,

    /// Raw boot filename or PSP `DISC_ID` text, without normalization.
    /// Always `None` for SNES and NES cartridge ROMs.
    pub serial: Option<String>,

    /// Lowercase, 32-character MD5 of the platform-selected identity content.
    pub identity_md5: String,

    /// RetroAchievements console ID: PS1 = 12, PS2 = 21, PSP = 41, SNES = 3, NES = 7.
    pub retroachievements_platform_id: u32,
}

/// Hash game content and return its detected platform and optional serial.
///
/// PlayStation serials come from the resolved boot executable; PSP serials come
/// from `DISC_ID` in PARAM.SFO (inside the ISO or PBP). Missing or malformed
/// serial metadata yields `None` without preventing identity hashing.
/// SNES and NES serials are `None`. M3U inputs return metadata from the first game.
///
/// # Errors
///
/// Returns the same input, detection, and content errors as [`generate_hash`].
pub fn game_info(input: &Path) -> Result<GameInfo, HashError> {
    hash::game_info(input, None)
}

/// Compute a lowercase, 32-character RetroAchievements-compatible MD5.
///
/// Automatically selects PlayStation, PlayStation 2, PSP, SNES, or NES.
/// Case-insensitive `.nes`/`.fds` hints select NES and `.bs`/`.fig`/`.sfc`/`.smc`/`.swc`
/// hints select SNES, even over NES/FDS header magic; other inputs use content
/// detection before optical media.
/// Reads filesystem metadata and platform-selected content for optical media,
/// or raw cartridge data for SNES/NES (up to 64 MiB, excluding recognized headers).
/// Does not scan physical sectors, build reports, extract serials, calculate
/// unrelated full-image integrity hashes, or access the network.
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
/// platform or a generic file hash.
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
