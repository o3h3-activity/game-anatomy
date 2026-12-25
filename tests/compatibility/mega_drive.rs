use super::check_reference;
use crate::common::{file_md5, write_bytes};
use game_anatomy::{
    GameInfo, Platform, game_info, game_info_with_platform, generate_hash,
    generate_hash_with_platform,
};

#[test]
fn rom_hints_and_explicit_playlists_hash_unmodified_bytes() {
    let expected = GameInfo {
        platform: Some(Platform::MegaDrive),
        serial: None,
        identity_md5: "86f4695276a2fc7938bf187d57415b69".into(),
        file_crc32: Some("5a235cbf".into()),
        file_md5: None,
    };

    for extension in ["MD", "Gen", "smd"] {
        let rom = write_bytes(extension, b"NES\x1a0123456789abpayload");
        let playlist = write_bytes("m3u", format!("{}\n", rom.path().display()).as_bytes());

        for path in [rom.path(), playlist.path()] {
            check_reference(path, "1", &expected.identity_md5);
            assert_eq!(game_info(path).unwrap(), expected);
            assert_eq!(
                game_info_with_platform(path, Platform::MegaDrive).unwrap(),
                expected
            );
            assert_eq!(generate_hash(path).unwrap(), expected.identity_md5);
        }
    }
}

#[test]
fn raw_and_interleaved_roms_share_a_serial_but_hash_the_original_bytes() {
    let mut raw = vec![0; 0x4000];
    raw[0x100..0x110].copy_from_slice(b"SEGA MEGA DRIVE ");
    raw[0x180..0x18e].copy_from_slice(b"GM 00001051-00");

    let mut smd = vec![0; 512 + raw.len()];
    smd[8..11].copy_from_slice(&[0xaa, 0xbb, 6]);

    for (index, &[even, odd]) in raw.as_chunks::<2>().0.iter().enumerate() {
        smd[512 + index] = odd;
        smd[512 + 8192 + index] = even;
    }

    for (extension, bytes) in [("bin", &raw), ("md", &raw), ("smd", &smd)] {
        let file = write_bytes(extension, bytes);
        let info = game_info(file.path()).unwrap();

        assert_eq!(info.serial.as_deref(), Some("GM 00001051-00"));
        assert_eq!(info.identity_md5, file_md5(file.path()));
        assert_eq!(
            info.file_crc32,
            Some(crate::common::file_crc32(file.path()))
        );
    }
}

#[test]
fn cartridge_system_names_identify_bin_roms_but_not_other_sega_platforms() {
    let mut bytes = [0; 512];

    for system in [
        b"SEGA GENESIS    ",
        b"SEGA MEGA DRIVE ",
        b"SEGA MEGADRIVE  ",
    ] {
        bytes[0x100..0x110].copy_from_slice(system);
        let rom = write_bytes("bin", &bytes);
        let expected = file_md5(rom.path());
        check_reference(rom.path(), "0", &expected);
        let info = game_info(rom.path()).unwrap();

        assert_eq!(info.platform, Some(Platform::MegaDrive));
        assert_eq!(info.identity_md5, expected);
    }

    bytes[..16].copy_from_slice(b"SEGADISCSYSTEM  ");
    let disc = write_bytes("bin", &bytes);

    assert!(generate_hash(disc.path()).is_err());

    bytes[..16].fill(0);
    bytes[0x100..0x110].copy_from_slice(b"SEGA 32X        ");
    let other = write_bytes("bin", &bytes);

    assert!(generate_hash(other.path()).is_err());
    assert_eq!(
        generate_hash_with_platform(other.path(), Platform::MegaDrive).unwrap(),
        file_md5(other.path())
    );
}
