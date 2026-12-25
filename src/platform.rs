use std::fmt;
use std::str::FromStr;

use crate::{ErrorKind, HashError};

// Generate the enum and every metadata lookup from the same declarations.
// No discriminant-to-array ordering invariant is imposed on future platforms.
macro_rules! platform_catalog {
    ($($variant:ident => ($slug:literal, $name:literal, $id:literal, [$($extension:literal),*])),+ $(,)?) => {
        /// An implemented platform-specific hash algorithm.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Platform {
            $(#[doc = $name] $variant),+
        }

        impl Platform {
            /// Every supported platform selector in stable display order.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The selector accepted by the Rust, CLI, and Python APIs.
            pub const fn slug(self) -> &'static str {
                match self { $(Self::$variant => $slug),+ }
            }

            /// The human-readable platform name.
            pub const fn display_name(self) -> &'static str {
                match self { $(Self::$variant => $name),+ }
            }

            /// The RetroAchievements console identifier for this platform.
            pub const fn retroachievements_platform_id(self) -> u32 {
                match self { $(Self::$variant => $id),+ }
            }

            /// Case-insensitive filename extensions which select this platform.
            pub const fn extensions(self) -> &'static [&'static str] {
                match self { $(Self::$variant => &[$($extension),*]),+ }
            }
        }
    };
}

platform_catalog! {
    PlayStation => ("ps1", "PlayStation", 12, []),
    PlayStation2 => ("ps2", "PlayStation 2", 21, []),
    PlayStationPortable => ("psp", "PlayStation Portable", 41, []),
    SuperNintendo => ("snes", "Super Nintendo / Super Famicom", 3, ["bs", "fig", "sfc", "smc", "swc"]),
    NintendoEntertainmentSystem => ("nes", "Nintendo Entertainment System / Famicom", 7, ["nes", "fds"]),
    NintendoDs => ("nds", "Nintendo DS", 18, ["nds"]),
    GameBoyAdvance => ("gba", "Game Boy Advance", 5, ["gba"]),
    GameBoyColor => ("gbc", "Game Boy Color", 6, ["gbc"]),
    GameBoy => ("gb", "Game Boy", 4, ["gb"]),
    MegaDrive => ("megadrive", "Mega Drive / Genesis", 1, ["md", "gen", "smd"]),
    Arcade => ("arcade", "Arcade", 27, ["zip", "7z", "neo"]),
    Nintendo64 => ("n64", "Nintendo 64", 2, ["z64", "v64", "n64", "ndd"]),
    Wii => ("wii", "Wii", 19, ["wad"]),
    GameCube => ("gamecube", "GameCube", 16, []),
    Atari2600 => ("atari2600", "Atari 2600", 25, ["a26"]),
    SegaSaturn => ("saturn", "Sega Saturn", 39, []),
    MasterSystem => ("sms", "Master System", 11, ["sms"]),
    GameGear => ("gg", "Game Gear", 15, ["gg"]),
}

impl Platform {
    pub(crate) fn info(self, identity_md5: String, serial: Option<String>) -> GameInfo {
        GameInfo {
            platform: Some(self),
            serial,
            identity_md5,
            file_crc32: None,
            file_md5: None,
        }
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.slug())
    }
}

impl FromStr for Platform {
    type Err = HashError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .iter()
            .copied()
            .find(|platform| platform.slug() == value)
            .ok_or_else(|| {
                let supported = Self::ALL
                    .iter()
                    .map(|platform| platform.slug())
                    .collect::<Vec<_>>()
                    .join(", ");

                HashError::new(
                    ErrorKind::InvalidPlatform,
                    format!("unsupported platform {value:?}; supported platforms: {supported}"),
                )
            })
    }
}

/// Game metadata and its RetroAchievements-compatible identity hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameInfo {
    /// The detected or explicitly selected platform; `None` for IMG fallback.
    pub platform: Option<Platform>,

    /// Embedded game identifier, not a unique identifier for a physical copy.
    /// PS1/PS2 return the boot filename; PSP returns `DISC_ID`. Nintendo
    /// cartridges and disks return game codes, GameCube/Wii discs return ID6,
    /// and Wii WADs return the full 16-digit lowercase hexadecimal title ID.
    /// Sega returns the product number (including the Mega Drive revision);
    /// Neo Geo `.neo` carts return the hexadecimal NGH number.
    ///
    /// `None` if no usable field is present, including ordinary NES cartridges,
    /// older Game Boy and SNES headers without a game code, arcade set names,
    /// Atari 2600, and automatic IMG fallback.
    pub serial: Option<String>,

    /// Lowercase, 32-character MD5 of the selected identity content.
    pub identity_md5: String,

    /// Lowercase, 8-character IEEE CRC32 of the complete resolved ROM file,
    /// excluding zero-padding added only to the identity hash. Present for
    /// cartridge platforms; `None` for Arcade, optical media, and IMG.
    pub file_crc32: Option<String>,

    /// Lowercase, 32-character MD5 of every byte of the exact standalone file,
    /// offset zero through EOF, header included. Present only from [`game_info`]
    /// and [`game_info_with_platform`] for a directly named regular file of at
    /// most 16 MiB that is a SNES ROM, or an NES ROM with an iNES / NES 2.0
    /// header larger than that 16-byte header. `None` for every other input,
    /// including headerless NES ROMs, FDS images, playlist entries, and files
    /// that change size while being read.
    ///
    /// [`game_info`]: crate::game_info
    /// [`game_info_with_platform`]: crate::game_info_with_platform
    pub file_md5: Option<String>,
}

impl GameInfo {
    /// The platform selector, or `"unknown"` for IMG fallback.
    pub fn platform_slug(&self) -> &'static str {
        self.platform.map_or("unknown", Platform::slug)
    }

    /// The RetroAchievements console ID, or `0` for IMG fallback.
    pub fn retroachievements_platform_id(&self) -> u32 {
        self.platform
            .map_or(0, Platform::retroachievements_platform_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Slugs are public selectors and IDs come from rcheevos `rc_consoles.h`;
    /// both are consumer-visible and must not drift.
    #[test]
    fn catalog_selectors_and_console_ids_are_stable() {
        let expected = [
            (Platform::PlayStation, "ps1", 12),
            (Platform::PlayStation2, "ps2", 21),
            (Platform::PlayStationPortable, "psp", 41),
            (Platform::SuperNintendo, "snes", 3),
            (Platform::NintendoEntertainmentSystem, "nes", 7),
            (Platform::NintendoDs, "nds", 18),
            (Platform::GameBoyAdvance, "gba", 5),
            (Platform::GameBoyColor, "gbc", 6),
            (Platform::GameBoy, "gb", 4),
            (Platform::MegaDrive, "megadrive", 1),
            (Platform::Arcade, "arcade", 27),
            (Platform::Nintendo64, "n64", 2),
            (Platform::Wii, "wii", 19),
            (Platform::GameCube, "gamecube", 16),
            (Platform::Atari2600, "atari2600", 25),
            (Platform::SegaSaturn, "saturn", 39),
            (Platform::MasterSystem, "sms", 11),
            (Platform::GameGear, "gg", 15),
        ];

        assert_eq!(Platform::ALL.len(), expected.len());

        for (platform, slug, id) in expected {
            assert_eq!(platform.slug(), slug);
            assert_eq!(platform.retroachievements_platform_id(), id);
            assert_eq!(slug.parse::<Platform>().unwrap(), platform);
        }

        assert_eq!(Platform::Wii.display_name(), "Wii");
        assert_eq!(Platform::GameCube.display_name(), "GameCube");
        assert_eq!(Platform::Atari2600.display_name(), "Atari 2600");
        assert_eq!(Platform::SegaSaturn.display_name(), "Sega Saturn");
        assert_eq!(Platform::MasterSystem.display_name(), "Master System");
        assert_eq!(Platform::GameGear.display_name(), "Game Gear");
    }

    #[test]
    fn img_fallback_reports_unknown_platform_and_zero_id() {
        let info = GameInfo {
            platform: None,
            serial: None,
            identity_md5: String::new(),
            file_crc32: None,
            file_md5: None,
        };

        assert_eq!(info.platform_slug(), "unknown");
        assert_eq!(info.retroachievements_platform_id(), 0);
    }

    #[test]
    fn invalid_selectors_are_case_sensitive_and_list_choices() {
        for selector in ["PS1", "unknown", ""] {
            let error = selector.parse::<Platform>().unwrap_err();

            assert_eq!(error.kind(), ErrorKind::InvalidPlatform);

            let message = error.to_string();
            let (_, choices) = message.split_once("supported platforms: ").unwrap();

            assert!(
                choices
                    .split(", ")
                    .eq(Platform::ALL.iter().map(|platform| platform.slug())),
                "{message}"
            );
        }
    }
}
