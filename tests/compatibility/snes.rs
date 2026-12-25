use std::fs::OpenOptions;
use std::path::Path;

use super::check_reference;
use crate::common::{file_crc32, file_md5, write_bytes};
use game_anatomy::{
    ErrorKind, GameInfo, Platform, game_info, generate_hash, generate_hash_with_platform,
};

fn rom(header: usize, mode: u8, size: usize) -> Vec<u8> {
    let mut bytes = vec![0xa5; size];
    bytes[..8].copy_from_slice(b"SNESROM!");
    bytes[size - 8..].copy_from_slice(b"ROM END!");
    let fields = &mut bytes[header..header + 64];
    fields.fill(0);
    fields[..21].copy_from_slice(b"GAME ANATOMY SNES    ");
    fields[0x15] = mode;
    fields[0x17] = (size.next_power_of_two() / 1024).ilog2() as u8;
    fields[0x19] = 1;
    // Complementary, not a full-ROM integrity checksum: patched ROMs can retain
    // a stale checksum and must still be identified from their internal header.
    fields[0x1c..0x1e].copy_from_slice(&0xedcbu16.to_le_bytes());
    fields[0x1e..0x20].copy_from_slice(&0x1234u16.to_le_bytes());
    fields[0x3c..0x3e].copy_from_slice(&0x8000u16.to_le_bytes());

    bytes
}

#[test]
fn snes_known_hashes_cover_mapping_modes_and_copier_headers() {
    let cases = [
        (
            "LoROM",
            0x7fc0,
            0x20,
            64 * 1024,
            "2559d891767ca2c18cb93774b31060df",
        ),
        (
            "FastROM",
            0x7fc0,
            0x30,
            64 * 1024,
            "d2a3cbc5c1347caa7fc1a5c2fb504a9f",
        ),
        (
            "HiROM",
            0xffc0,
            0x21,
            128 * 1024,
            "764b5febbf6f2c020f3bc7bcb5ef0106",
        ),
        (
            "ExLoROM",
            0x407fc0,
            0x32,
            5 * 1024 * 1024,
            "be51afb5f8d53321e396a7b6813d7475",
        ),
        (
            "ExHiROM",
            0x40ffc0,
            0x35,
            6 * 1024 * 1024,
            "ab9aa52defe22e5524ca138ba95da58e",
        ),
        (
            "SPC7110",
            0xffc0,
            0x3a,
            3 * 1024 * 1024,
            "7e4f7f1775f7be3e4871b7ecb5280ab6",
        ),
        (
            "SA-1",
            0x7fc0,
            0x23,
            64 * 1024,
            "80ff914036d4c13d87301bfd57040d1a",
        ),
        (
            "HiROM FastROM",
            0xffc0,
            0x31,
            128 * 1024,
            "d3ff2508c9079d9732e8f64191562a4e",
        ),
        (
            "ExHiROM SlowROM",
            0x40ffc0,
            0x25,
            5 * 1024 * 1024,
            "88791397cbcb69bf5578944beee3dc85",
        ),
    ];

    for (name, header, mode, size, expected) in cases {
        let bytes = rom(header, mode, size);
        let raw = write_bytes("bin", &bytes);

        let mut copied = vec![0x42; 512];
        copied.extend_from_slice(&bytes);
        // The .bin copy exercises content detection behind a copier header.
        let copied_bin = write_bytes("bin", &copied);
        let copied = write_bytes("SMC", &copied);

        for image in [raw.path(), copied.path(), copied_bin.path()] {
            check_reference(image, "3", expected);

            assert_eq!(
                game_info(image).unwrap(),
                GameInfo {
                    platform: Some(Platform::SuperNintendo),
                    serial: None,
                    identity_md5: expected.into(),
                    file_crc32: Some(file_crc32(image)),
                    file_md5: Some(file_md5(image)),
                },
                "{name}: {}",
                image.display()
            );
        }

        println!("SNES {name}: {expected}");
    }
}

#[test]
fn expanded_codes_follow_the_mapping_and_copier_prefix() {
    for (offset, mode) in [
        (0x7fc0, 0x20),
        (0xffc0, 0x31),
        (0x407fc0, 0x32),
        (0x40ffc0, 0x35),
    ] {
        let mut bytes = rom(offset, mode, offset + 64);
        bytes[offset - 14..offset - 10].copy_from_slice(b"A3JE");

        let legacy_rom = write_bytes("sfc", &bytes);
        assert_eq!(game_info(legacy_rom.path()).unwrap().serial, None);

        bytes[offset + 0x1a] = 0x33;
        let mut copied = vec![0; 512];
        copied.extend_from_slice(&bytes);

        for (extension, data) in [("sfc", &bytes), ("bin", &copied)] {
            let file = write_bytes(extension, data);
            let info = game_info(file.path()).unwrap();

            assert_eq!(info.serial.as_deref(), Some("A3JE"));
            assert_eq!(info.identity_md5, generate_hash(file.path()).unwrap());
            assert_eq!(info.file_md5, Some(file_md5(file.path())));
        }
    }
}

#[test]
fn snes_file_crc32_includes_the_copier_header() {
    let rom_bytes = [0x55; 8192];
    let mut copied_bytes = vec![0x42; 512];
    copied_bytes.extend_from_slice(&rom_bytes);

    let raw = write_bytes("sfc", &rom_bytes);
    let copied = write_bytes("smc", &copied_bytes);

    let raw_info = game_info(raw.path()).unwrap();
    let copied_info = game_info(copied.path()).unwrap();

    assert_eq!(raw_info.identity_md5, copied_info.identity_md5);

    // Pinned zlib.crc32 values of the exact bytes written, independent of crc32fast.
    assert_eq!(raw_info.file_crc32.as_deref(), Some("fcbffd0b"));
    assert_eq!(copied_info.file_crc32.as_deref(), Some("7fd63dba"));
}

#[test]
fn snes_file_md5_covers_every_byte_including_the_copier_header() {
    // Copier headers are recognized only on 8 KiB-aligned payloads; the copied
    // dump still spans several read chunks and ends mid-chunk.
    let rom_bytes: Vec<u8> = (0..=255).cycle().take(3 * 64 * 1024).collect();
    let mut copied_bytes = vec![0x42; 512];
    copied_bytes.extend_from_slice(&rom_bytes);

    let raw = write_bytes("sfc", &rom_bytes);
    let copied = write_bytes("smc", &copied_bytes);

    let raw_info = game_info(raw.path()).unwrap();
    let copied_info = game_info(copied.path()).unwrap();

    assert_eq!(raw_info.file_md5, Some(file_md5(raw.path())));
    assert_eq!(copied_info.file_md5, Some(file_md5(copied.path())));
    assert_ne!(raw_info.file_md5, copied_info.file_md5);
    // The identity MD5 still skips the copier header, so both dumps share it.
    assert_eq!(raw_info.identity_md5, copied_info.identity_md5);
    assert_ne!(Some(copied_info.identity_md5), copied_info.file_md5);
}

#[test]
fn snes_file_md5_is_reported_up_to_sixteen_mebibytes_inclusive() {
    const MAX_FILE_MD5_BYTES: u64 = 16 * 1024 * 1024;

    for (size, reported) in [(MAX_FILE_MD5_BYTES, true), (MAX_FILE_MD5_BYTES + 1, false)] {
        let image = write_bytes("sfc", &[0x42; 8192]);
        OpenOptions::new()
            .write(true)
            .open(image.path())
            .unwrap()
            .set_len(size)
            .unwrap();
        image.overwrite(size - 4, b"tail");

        let info = game_info(image.path()).unwrap();

        assert_eq!(
            info.file_md5,
            reported.then(|| file_md5(image.path())),
            "{size}"
        );
        // The whole-file CRC32 is unaffected by the MD5 cap.
        assert_eq!(info.file_crc32, Some(file_crc32(image.path())), "{size}");
    }
}

#[test]
fn snes_extension_hints_accept_nonstandard_internal_metadata() {
    let cases: [(usize, &[u8], &str); 3] = [
        (0x1c, &[0xff, 0, 0, 0], "0e439a19c685fdb08b02a8e104dcb300"),
        (0x1c, &[0, 0, 0, 0], "3ea7d5dc1956bdeb7050d4212c4db45e"),
        (0x15, &[0], "5e12617eaa082179921d5aa626a71ad9"),
    ];

    for (field, replacement, expected) in cases {
        let mut bytes = rom(0x7fc0, 0x20, 64 * 1024);
        bytes[0x7fc0 + field..0x7fc0 + field + replacement.len()].copy_from_slice(replacement);
        let mut copied = vec![0x42; 512];
        copied.extend_from_slice(&bytes);

        for extension in ["sFc", "SmC", "Bs", "fIg", "swC"] {
            let raw = write_bytes(extension, &bytes);
            let copied = write_bytes(extension, &copied);

            for image in [raw.path(), copied.path()] {
                check_reference(image, "0", expected);
                assert_eq!(generate_hash(image).unwrap(), expected, "{extension}");
            }
        }
    }
}

#[test]
fn snes_extension_hints_follow_the_resolved_playlist_entry() {
    let image = write_bytes("SFC", &[0; 64 * 1024]);

    let playlist = write_bytes(
        "M3U",
        format!("{}\n", image.path().file_name().unwrap().to_str().unwrap()).as_bytes(),
    );

    let expected = "fcd6bcb56c1689fcef28b57c22475bad";

    check_reference(playlist.path(), "0", expected);

    // The CRC32 covers the resolved ROM, not the playlist text.
    assert_eq!(
        game_info(playlist.path()).unwrap(),
        GameInfo {
            platform: Some(Platform::SuperNintendo),
            serial: None,
            identity_md5: expected.into(),
            file_crc32: Some(file_crc32(image.path())),
            // A playlist entry is not the exact standalone file.
            file_md5: None,
        }
    );
}

#[test]
fn snes_extension_hints_do_not_override_explicit_platform_selection() {
    let image = write_bytes("sfc", &[0; 64 * 1024]);

    assert_eq!(
        generate_hash(image.path()).unwrap(),
        "fcd6bcb56c1689fcef28b57c22475bad"
    );

    for platform in [
        Platform::PlayStation,
        Platform::PlayStation2,
        Platform::PlayStationPortable,
    ] {
        assert!(generate_hash_with_platform(image.path(), platform).is_err());
    }
}

/// Auto-detection must fail for a reason other than the SNES reader: a header
/// probe that reads past EOF or mis-validates fields would surface as an
/// SNES-specific error instead.
fn assert_auto_detection_rejects(path: &Path, context: &str) {
    let error = generate_hash(path).expect_err(context).to_string();
    assert!(!error.contains("SNES"), "{context}: {error}");
}

#[test]
fn snes_ambiguous_extensions_require_internal_header_evidence() {
    let original = rom(0x7fc0, 0x20, 64 * 1024);

    for (field, value) in [(0x15, 0x21), (0x1c, 0), (0x3d, 0x7f)] {
        let mut bytes = original.clone();
        bytes[0x7fc0 + field] = value;
        let image = write_bytes("bin", &bytes);
        assert_auto_detection_rejects(image.path(), &format!("invalid field {field:#x}"));
    }

    let unknown = write_bytes("rom", &[0; 64 * 1024]);
    assert_auto_detection_rejects(unknown.path(), "signatureless .rom");

    // A header cut off by end-of-file must be skipped, not read past EOF.
    let truncated = write_bytes("bin", &original[..0x7fff]);
    assert_auto_detection_rejects(truncated.path(), "truncated header");
}

#[test]
fn snes_explicit_selection_handles_signatureless_roms_and_exact_header_boundary() {
    let mut bytes = vec![0x42; 512];
    bytes.extend_from_slice(&[0x61; 8192]);

    for (suffix, expected) in [
        (None, "221994040b14294bdf7fbc128e66633c"),
        (Some(0x61), "eefaceafecbc9044ca357ad35d16bcd5"),
    ] {
        if let Some(suffix) = suffix {
            bytes.push(suffix);
        }

        let image = write_bytes("rom", &bytes);
        assert!(generate_hash(image.path()).is_err());

        check_reference(image.path(), "3", expected);

        assert_eq!(
            generate_hash_with_platform(image.path(), "snes".parse().unwrap()).unwrap(),
            expected
        );
    }
}

#[test]
fn snes_caps_input_before_deciding_whether_to_skip_a_copier_header() {
    let image = write_bytes("sfc", &[0x42; 512]);
    let limit = 64 * 1024 * 1024;
    OpenOptions::new()
        .write(true)
        .open(image.path())
        .unwrap()
        .set_len(limit + 512)
        .unwrap();

    image.overwrite(limit, &[0x69; 512]);

    let expected = "acec3ff6b03e974748ba9f549521be68";

    check_reference(image.path(), "3", expected);

    assert_eq!(
        generate_hash_with_platform(image.path(), "snes".parse().unwrap()).unwrap(),
        expected
    );

    // The identity MD5 stops at the cap; the file CRC32 must cover the bytes past it.
    let info = game_info(image.path()).unwrap();

    assert_eq!(info.identity_md5, expected);
    assert_eq!(info.file_crc32, Some(file_crc32(image.path())));
    assert_eq!(info.file_md5, None);
}

#[test]
fn snes_rejects_missing_rom_payload_and_does_not_override_pbp_media() {
    let platform = "snes".parse().unwrap();

    for (bytes, kind) in [
        (b"".as_slice(), ErrorKind::MissingContent),
        (&[0x42; 512], ErrorKind::MissingContent),
        (b"\0PBPnot a SNES cartridge", ErrorKind::UnsupportedMedia),
    ] {
        let image = write_bytes("sfc", bytes);
        assert_eq!(
            generate_hash_with_platform(image.path(), platform)
                .unwrap_err()
                .kind(),
            kind
        );
    }

    // In automatic mode, PBP magic outranks the SNES extension hint.
    let mut bytes = vec![b'B'; 1024];
    bytes[..4].copy_from_slice(b"\0PBP");
    let pbp = write_bytes("sfc", &bytes);

    let info = game_info(pbp.path()).unwrap();

    assert_eq!(info.platform, Some(Platform::PlayStationPortable));
    assert_eq!(info.identity_md5, "67c125036bf47ede8ce642c05f304fb0");
}
