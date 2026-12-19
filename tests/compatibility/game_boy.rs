use super::check_reference;
use crate::common::write_bytes;
use game_anatomy::{
    GameInfo, Platform, game_info, game_info_with_platform, generate_hash,
    generate_hash_with_platform,
};

const HANDHELDS: [(Platform, &str); 3] = [
    (Platform::GameBoyAdvance, "GbA"),
    (Platform::GameBoyColor, "gBc"),
    (Platform::GameBoy, "GB"),
];

#[test]
fn extension_selects_the_platform_without_stripping_header_bytes() {
    let expected = "86f4695276a2fc7938bf187d57415b69";

    for (platform, extension) in HANDHELDS {
        let rom = write_bytes(extension, b"NES\x1a0123456789abpayload");
        let playlist = write_bytes("m3u", format!("{}\n", rom.path().display()).as_bytes());

        let expected_info = GameInfo {
            platform: Some(platform),
            serial: None,
            identity_md5: expected.into(),
            file_crc32: Some("5a235cbf".into()),
            file_md5: None,
        };

        for path in [rom.path(), playlist.path()] {
            check_reference(path, "0", expected);
            assert_eq!(game_info(path).unwrap(), expected_info);
            assert_eq!(generate_hash(path).unwrap(), expected);
        }
    }
}

#[test]
fn explicit_selection_hashes_short_inputs_without_guessing_the_console() {
    let short = write_bytes("rom", b"abc");
    let empty = write_bytes("img", b"");

    assert!(generate_hash(short.path()).is_err());
    assert_eq!(game_info(empty.path()).unwrap().platform, None);

    for (platform, _) in HANDHELDS {
        let console_id = platform.retroachievements_platform_id().to_string();

        for (path, expected) in [
            (short.path(), "900150983cd24fb0d6963f7d28e17f72"),
            (empty.path(), "d41d8cd98f00b204e9800998ecf8427e"),
        ] {
            check_reference(path, &console_id, expected);
            let info = game_info_with_platform(path, platform).unwrap();

            assert_eq!(info.platform, Some(platform));
            assert_eq!(info.identity_md5, expected);
            assert_eq!(
                generate_hash_with_platform(path, platform).unwrap(),
                expected
            );
        }
    }
}

#[test]
fn identity_stops_at_64_mib_but_crc32_includes_the_tail() {
    let rom = write_bytes("gba", b"");
    // A sparse zero prefix, with one marker inside the cap and 17 beyond it.
    rom.overwrite(64 * 1024 * 1024 - 1, &[0x7f; 18]);

    let expected = "43d04384a2a9dc10a01de7e82c363488";
    check_reference(rom.path(), "5", expected);

    let info = game_info(rom.path()).unwrap();

    assert_eq!(info.identity_md5, expected);
    assert_eq!(info.file_crc32.as_deref(), Some("beb64e07"));
}

#[test]
fn handheld_selection_hashes_pbp_magic_as_rom_bytes() {
    let expected = "a56232bcbaabce1b1d343d1c8f9b70c8";
    let pbp = write_bytes("pbp", b"\0PBPraw image");

    for (platform, extension) in HANDHELDS {
        let rom = write_bytes(extension, b"\0PBPraw image");
        check_reference(rom.path(), "0", expected);
        let info = game_info(rom.path()).unwrap();

        assert_eq!(info.platform, Some(platform));
        assert_eq!(info.identity_md5, expected);
        assert_eq!(generate_hash(rom.path()).unwrap(), expected);

        let id = platform.retroachievements_platform_id().to_string();
        check_reference(pbp.path(), &id, expected);

        assert_eq!(game_info_with_platform(pbp.path(), platform).unwrap(), info);
        assert_eq!(
            generate_hash_with_platform(pbp.path(), platform).unwrap(),
            expected
        );
    }
}

#[test]
fn explicit_handheld_selection_hashes_playlist_bytes_without_opening_entries() {
    let playlist = write_bytes("m3u", b"missing.gb\n");
    let expected = "e3767f3312b278091a71e2e284f882e9";

    for (platform, _) in HANDHELDS {
        let id = platform.retroachievements_platform_id().to_string();
        check_reference(playlist.path(), &id, expected);
        let info = game_info_with_platform(playlist.path(), platform).unwrap();

        assert_eq!(info.platform, Some(platform));
        assert_eq!(info.identity_md5, expected);
        assert_eq!(info.file_crc32.as_deref(), Some("8b6d05d8"));
        assert_eq!(
            generate_hash_with_platform(playlist.path(), platform).unwrap(),
            expected
        );
    }
}
