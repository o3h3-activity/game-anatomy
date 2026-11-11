//! Offline RetroAchievements-compatible game hashes with automatic or explicit platform selection.
//!
//! Supports PlayStation, PlayStation 2, PSP, Super Nintendo / Super Famicom,
//! NES / Famicom, and Nintendo DS. The returned MD5 identifies platform-selected
//! content, not necessarily the entire image or ROM.
//! Streaming MD5 uses RustCrypto's `md-5` crate; lowercase encoding uses `hex`.
//! MD5 is required for compatibility, not cryptographic integrity.
//!
//! The CLI accepts one file path and an optional `--platform ps1|ps2|psp|snes|nes|nds`:
//!
//! ```text
//! cargo run --quiet -- "games/Tokyo Xtreme Racer 3.ISO"
//! ```
//!
//! Successful output is only the lowercase MD5 followed by a newline. Errors
//! go to stderr with a nonzero exit status and no hash on stdout.
//! Supply an ISO, BIN, MDF, CUE sheet, PSP PBP, raw SNES/NES/DS ROM, IMG, or M3U playlist;
//! for MDS/MDF pairs, use the MDF. Playlists select the first referenced game,
//! not the playlist text.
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
//! Automatic, case-insensitive `.img` inputs use rcheevos' unmodified file-prefix hash
//! of at most 64 MiB, before content detection. Metadata reports `platform="unknown"`,
//! `serial=None`, and console ID `0`. No filesystem or game extraction is performed.
//! Explicit platform selection bypasses this IMG fallback.
//!
//! [`generate_hash`] and [`game_info`] use media contents or console-specific filename
//! hints. Case-insensitive `.nds` selects Nintendo DS; `.nes`/`.fds` select NES;
//! `.bs`/`.fig`/`.sfc`/`.smc`/`.swc` select SNES. Filename hints do not validate
//! internal cartridge metadata and outrank NES/FDS header magic. Without a hint,
//! NES/FDS header magic selects NES; outside automatic IMG selection, recognized
//! PBP magic always selects PSP.
//! Ambiguous `.bin`, `.rom`, and `.zip` extensions never select a console.
//! SNES content detection checks internal LoROM, HiROM, ExLoROM, or ExHiROM headers.
//! Use [`generate_hash_with_platform`] or [`game_info_with_platform`] when the
//! platform is known but identifying evidence and filename hints are absent.
//! Explicit selection overrides filename hints without auto-detection or fallback;
//! it still requires that hasher's media and content. Only implemented platforms
//! are selectable. Automatic generic hashing is limited to `.img`; other unknown
//! formats, generic platform selectors, and ZIP extraction remain unsupported.
//! The SNES hasher caps input at 64 MiB, then skips a 512-byte copier header if
//! the selected size modulo 8192 is 512. It performs no deinterleaving or byte swapping.
//! The NES hasher also caps input at 64 MiB before removing a 16-byte NES/FDS header,
//! and removes it only when more than 16 bytes are present. iNES and NES 2.0 use
//! the same algorithm: trainers and trailing data remain, declared sizes are ignored.
//! Empty and header-only NES inputs are hashed as-is, matching rcheevos.
//! Nintendo DS hashes the first 352 header bytes, the declared ARM9 and ARM7 code
//! sections, then 2560 icon/banner bytes, zero-padding a short or missing banner.
//! A recognized 512-byte SuperCard wrapper is skipped, including for section offsets.
//! Combined ARM code sizes must not exceed 16 MiB; the ROM itself is not capped.
//! Truncated headers or code sections are rejected. Nintendo DS selection requires
//! a `.nds` filename hint or an explicit platform; logo/CRC validation is not required.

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
/// String selectors use the exact slugs `ps1`, `ps2`, `psp`, `snes`, `nes`, and `nds`. Unknown or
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

    /// Nintendo DS (RetroAchievements console ID 18).
    NintendoDs,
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
            "nds" => Ok(Self::NintendoDs),

            _ => Err(HashError::new(format!(
                "unsupported platform {value:?}; supported platforms: ps1, ps2, psp, snes, nes, nds"
            ))),
        }
    }
}

/// Game metadata and its RetroAchievements-compatible identity hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameInfo {
    /// Platform slug: `ps1`, `ps2`, `psp`, `snes`, `nes`, `nds`, or `unknown` for IMG fallback.
    pub platform: &'static str,

    /// Raw boot filename or PSP `DISC_ID` text, without normalization.
    /// Always `None` for SNES, NES, DS, and generic IMG hashing.
    pub serial: Option<String>,

    /// Lowercase, 32-character MD5 of the selected identity content.
    pub identity_md5: String,

    /// Lowercase, 8-character IEEE CRC32 of the entire resolved ROM file.
    /// Includes headers, wrappers, padding stored in the file, and bytes beyond
    /// identity-hash limits; excludes zero-padding added only to the identity hash.
    /// Present only for SNES, NES (including FDS), and Nintendo DS.
    pub file_crc32: Option<String>,

    /// RetroAchievements console ID: PS1 = 12, PS2 = 21, PSP = 41, SNES = 3, NES = 7, DS = 18.
    /// Generic IMG fallback uses 0 (unknown); it does not identify a console.
    pub retroachievements_platform_id: u32,
}

/// Hash game content and return its platform, optional serial, and cartridge CRC32.
///
/// PlayStation serials come from the resolved boot executable; PSP serials come
/// from `DISC_ID` in PARAM.SFO (inside the ISO or PBP). Missing or malformed
/// serial metadata yields `None` without preventing identity hashing.
/// SNES, NES, DS, and generic IMG serials are `None`.
/// SNES, NES (including FDS), and DS return a whole-file CRC32, including headers,
/// wrappers, and padding stored in the file, with no size cap. Other platforms leave
/// `file_crc32` as `None`.
/// M3U inputs return metadata from the first game.
///
/// # Errors
///
/// Returns the input, detection, and content errors described in [`generate_hash`].
/// Cartridge CRC32 metadata additionally requires reading the complete ROM file.
pub fn game_info(input: &Path) -> Result<GameInfo, HashError> {
    hash::game_info(input, None)
}

/// Compute a lowercase, 32-character RetroAchievements-compatible MD5.
///
/// Automatically selects PlayStation, PlayStation 2, PSP, SNES, NES, or Nintendo DS.
/// Case-insensitive `.nds` selects DS, `.nes`/`.fds` select NES, and
/// `.bs`/`.fig`/`.sfc`/`.smc`/`.swc` select SNES, even over NES/FDS header magic;
/// other inputs use content detection before optical media.
/// Automatic `.img` inputs instead use a generic, unmodified prefix hash of at most
/// 64 MiB, without content detection; their platform is `unknown` and console ID is 0.
/// Reads filesystem metadata and platform-selected content for optical media,
/// or raw cartridge data for SNES/NES (up to 64 MiB, excluding recognized headers).
/// Nintendo DS reads its header, declared ARM code, and zero-padded banner.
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
/// NES, SNES, and DS include the whole-file CRC32 described in [`game_info`].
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
/// without extracting serial metadata or computing a whole-file CRC32.
pub fn generate_hash_with_platform(input: &Path, platform: Platform) -> Result<String, HashError> {
    hash::generate_hash(input, Some(platform))
}
