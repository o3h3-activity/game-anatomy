use std::path::Path;
use std::process::Command;

use game_anatomy::{
    ErrorKind, GameInfo, Platform, game_info, game_info_with_platform, generate_hash,
    generate_hash_with_platform,
};
use md5::{Digest, Md5};

use super::{check_reference, check_reference_rejects, upstream};
use crate::common::{TempTree, write_bytes};

const SYSTEMS: [(Platform, &str); 2] =
    [(Platform::MasterSystem, "sMs"), (Platform::GameGear, "Gg")];

fn raw_info(platform: Platform, bytes: &[u8]) -> GameInfo {
    GameInfo {
        platform: Some(platform),
        serial: None,
        identity_md5: hex::encode(Md5::digest(bytes)),
        file_crc32: Some(format!("{:08x}", crc32fast::hash(bytes))),
        file_md5: None,
    }
}

fn check_auto(path: &Path, expected: &GameInfo) {
    check_reference(path, "0", &expected.identity_md5);
    assert_eq!(generate_hash(path).unwrap(), expected.identity_md5);
    assert_eq!(&game_info(path).unwrap(), expected);
}

fn check_explicit(path: &Path, expected: &GameInfo) {
    let platform = expected.platform.unwrap();
    let id = platform.retroachievements_platform_id().to_string();
    check_reference(path, &id, &expected.identity_md5);
    assert_eq!(
        generate_hash_with_platform(path, platform).unwrap(),
        expected.identity_md5
    );
    assert_eq!(&game_info_with_platform(path, platform).unwrap(), expected);
}

fn check_both_extensions(bytes: &[u8]) {
    for (platform, extension) in SYSTEMS {
        let rom = write_bytes(extension, bytes);
        check_auto(rom.path(), &raw_info(platform, bytes));
    }
}

fn check_cartridge_size(kib: u32, golden: Option<&str>) {
    let image = upstream::generic_file(kib * 1024);
    let tree = TempTree::new();
    for (platform, filename) in [
        (Platform::MasterSystem, "test.sms"),
        (Platform::GameGear, "test.gg"),
    ] {
        let expected = raw_info(platform, &image);
        if let Some(md5) = golden {
            assert_eq!(expected.identity_md5, md5, "{filename}: {kib} KiB");
        }
        let rom = tree.file(filename, &image);
        check_explicit(&rom, &expected);
        check_auto(&rom, &expected);
    }
}

#[test]
fn upstream_full_file() {
    // test_rc_hash_rom.c: test_hash_full_file for Master System and Game Gear.
    // The two consoles must also agree on each other's published vector.
    check_cartridge_size(128, Some("a0f425b23200568132ba76b2405e3933"));
    check_cartridge_size(512, Some("68f0f13b598e0b66461bc578375c3888"));
}

#[test]
fn cartridge_sizes_hash_every_byte_without_normalization() {
    // Other full-file vectors from test_rc_hash_rom.c use the same generator.
    for (kib, golden) in [
        (8, Some("ce1127f881b40ce6a67ecefba50e2835")),
        (16, Some("455f07d8500f3fabc54906737866167f")),
        (24, None),
        (32, Some("6a2305a2b6675a97ff792709be1ca857")),
        (48, None),
        (64, Some("8e6576cd5c21e44e0bbfc4480577b040")),
        (256, None),
        (384, None),
        (768, None),
        (1024, Some("da9461b3b0f74becc3ccf6c2a094c516")),
        (2048, Some("cf86acf519625a25a17b1246975e90ae")),
        (4096, Some("a247ec8a8c42e18fcb80702dfadac14b")),
    ] {
        check_cartridge_size(kib, golden);
    }
}

#[test]
fn streaming_boundaries_preserve_every_rom_byte() {
    const CHUNK: usize = 65536;
    let mut image = upstream::generic_file((2 * CHUNK + 1) as u32);
    image[CHUNK - 2..=CHUNK].copy_from_slice(&[1, 2, 3]);
    image[2 * CHUNK - 2..=2 * CHUNK].copy_from_slice(&[4, 5, 6]);
    for boundary in [CHUNK, 2 * CHUNK] {
        for size in boundary - 1..=boundary + 1 {
            check_both_extensions(&image[..size]);
        }
    }
}

fn sega_rom(size: usize, region_size: u8) -> Vec<u8> {
    let mut image = vec![0; size];
    image[size - 16..size - 8].copy_from_slice(b"TMR SEGA");
    image[size - 1] = region_size;
    image
}

#[test]
fn sega_header_location_and_region_do_not_select_or_trim_the_rom() {
    // TMR SEGA can appear at the end of the first 8, 16 or 32 KiB. The
    // region nibble can even describe the other system (e.g. SMS mode on GG).
    for (size, region_size) in [(8192, 0x4a), (16384, 0x6b), (32768, 0x4c)] {
        let image = sega_rom(size, region_size);
        let bin = write_bytes("bin", &image);
        assert!(game_info(bin.path()).is_err());

        for (platform, extension) in SYSTEMS {
            let expected = raw_info(platform, &image);
            let rom = write_bytes(extension, &image);
            check_auto(rom.path(), &expected);
            check_explicit(bin.path(), &expected);
        }
    }
}

#[test]
fn sega_header_fields_are_identity_bytes() {
    for (size, region_size) in [(8192, 0x4a), (16384, 0x6b), (32768, 0x4c)] {
        let mut image = sega_rom(size, region_size);

        // Every mutation changes the hash, but only one sets a product code.
        for (field, mask, serial) in [
            (0, 1, None),          // signature
            (8, 1, None),          // reserved
            (10, 1, None),         // checksum
            (12, 1, Some("0001")), // product code
            (14, 1, None),         // version
            (15, 0x20, None),      // region
            (15, 1, None),         // declared size
        ] {
            let offset = size - 16 + field;
            image[offset] ^= mask;

            for (platform, extension) in SYSTEMS {
                let mut expected = raw_info(platform, &image);
                expected.serial = serial.map(str::to_owned);

                check_auto(write_bytes(extension, &image).path(), &expected);
            }

            image[offset] ^= mask;
        }
    }
}

#[test]
fn product_code_decodes_decimal_digits_and_the_prefix_but_not_the_revision() {
    for (platform, extension) in SYSTEMS {
        for size in [8192, 16384, 32768] {
            let mut rom = sega_rom(size, 0x4c);

            for (encoded, serial) in [
                ([0x26, 0x70, 0x01], Some("7026")),
                ([0x26, 0x70, 0x2f], Some("27026")),
                ([0x26, 0x70, 0xa0], Some("107026")),
                ([0x2f, 0x70, 0x10], None),
            ] {
                rom[size - 4..size - 1].copy_from_slice(&encoded);
                let file = write_bytes(extension, &rom);

                let mut expected = raw_info(platform, &rom);
                expected.serial = serial.map(str::to_owned);

                check_auto(file.path(), &expected);
                check_explicit(file.path(), &expected);
            }
        }
    }
}

#[test]
fn bank_order_and_duplicate_banks_affect_identity() {
    for layout in ["A", "AA", "AB", "BA", "ABAB", "AABB", "ABCD", "DCBA"] {
        let image: Vec<_> = layout
            .bytes()
            .flat_map(|bank| std::iter::repeat_n(bank, 16 * 1024))
            .collect();
        check_both_extensions(&image);
    }
}

#[test]
fn copier_prefix_mirrored_banks_and_trailing_padding_are_identity_bytes() {
    let bank = upstream::generic_file(32768);
    let mut image = vec![0x5a; 512];
    image.extend_from_slice(&bank);
    image.extend_from_slice(&bank);
    image.extend_from_slice(&[0xff, 0, 0xff]);
    for bytes in [
        &image[..512 + bank.len()],
        &image[..image.len() - 3],
        &image,
    ] {
        check_both_extensions(bytes);
    }
}

#[test]
fn short_roms_and_foreign_magic_are_not_probed() {
    let tree = TempTree::new();
    for (platform, extension) in SYSTEMS {
        for bytes in [
            &b""[..],
            b"abc",
            b"\0PBPraw image",
            b"NES\x1a0123456789abpayload",
        ] {
            let rom = tree.file(format!(".{extension}"), bytes);
            check_auto(&rom, &raw_info(platform, bytes));
        }
    }
}

#[test]
fn explicit_platform_overrides_other_cartridge_archive_and_img_hints() {
    let tree = TempTree::new();
    let nes = &b"NES\x1a0123456789abpayload"[..];
    let mut smc = upstream::generic_file(512 + 32768);
    smc[..512].fill(0);
    let mut neo = vec![0; 4096 + 4];
    neo[..4].copy_from_slice(b"NEO\x01");
    neo[4096..].copy_from_slice(b"cart");

    for (name, bytes) in [
        ("game", nes),
        ("game.nes", nes),
        ("game.sms", nes),
        ("game.gg", nes),
        ("game.img", nes),
        ("game.zip", nes),
        ("game.7z", nes),
        ("game.rom", nes),
        ("game.smc", &smc),
        ("game.z64", b"\x37\x80\x40\x12swapped!"),
        ("game.pbp", b"\0PBPraw image"),
        ("game.neo", &neo),
    ] {
        let path = tree.file(name, bytes);
        for (platform, _) in SYSTEMS {
            check_explicit(&path, &raw_info(platform, bytes));
        }
    }
}

#[test]
fn same_rom_bytes_have_distinct_platform_metadata() {
    let tree = TempTree::new();
    // Game Gear region, even when the file is explicitly named as an SMS ROM.
    let image = sega_rom(32768, 0x6c);
    let sms = game_info(&tree.file("game.sms", &image)).unwrap();
    let gg = game_info(&tree.file("game.gg", &image)).unwrap();
    assert_eq!(sms, raw_info(Platform::MasterSystem, &image));
    assert_eq!(gg, raw_info(Platform::GameGear, &image));
    assert_eq!(sms.retroachievements_platform_id(), 11);
    assert_eq!(gg.retroachievements_platform_id(), 15);
    assert_eq!(sms.identity_md5, gg.identity_md5);
    assert_eq!(sms.file_crc32, gg.file_crc32);
}

#[test]
fn ambiguous_extensions_do_not_invent_a_platform() {
    let tree = TempTree::new();
    let image = sega_rom(32768, 0x6c);
    let expected = SYSTEMS.map(|(platform, _)| raw_info(platform, &image));
    for name in ["game.bin", "game.rom", "game"] {
        let path = tree.file(name, &image);
        // The C iterator can return a generic digest without identifying a console.
        check_reference(&path, "0", &expected[0].identity_md5);
        assert!(game_info(&path).is_err(), "{name}");
        assert!(generate_hash(&path).is_err(), "{name}");
        for info in &expected {
            check_explicit(&path, info);
        }
    }
}

#[test]
fn explicit_bin_hashes_ignore_the_iterators_disc_probe_threshold() {
    const LIMIT: u64 = 32 * 1024 * 1024;
    let bin = write_bytes("bin", b"SEGADISCSYSTEM  ");
    // Identify cooked sectors even when the file ends in a partial sector.
    bin.overwrite(16 * 2048, b"\x01CD001\x01");

    // At 32 MiB the C iterator hashes every byte. One byte later it tries
    // disc algorithms first, and Sega CD takes just the first 512 bytes.
    let at_limit = "253068dd030ed1173c13042112c7faf3";
    let over_limit = "c103c40c451cf5d723d454f13cc2d5f2";
    let disc_header = "72870af9589f883cba12097911bf9bcf";
    let no_marker = "358e35a2d3cddd28f3142643d7885bfd";
    for (offset, byte, raw, automatic) in [
        (LIMIT - 1, 0x7f, at_limit, at_limit),
        (LIMIT, 0x42, over_limit, disc_header),
        // Removing the disc marker restores the full-file fallback.
        (0, 0, no_marker, no_marker),
    ] {
        bin.overwrite(offset, &[byte]);
        check_reference(bin.path(), "0", automatic);
        assert!(game_info(bin.path()).is_err());
        for (platform, _) in SYSTEMS {
            let id = platform.retroachievements_platform_id().to_string();
            check_reference(bin.path(), &id, raw);
            assert_eq!(
                generate_hash_with_platform(bin.path(), platform).unwrap(),
                raw
            );
        }
    }
}

fn check_rejected(path: &Path, kind: ErrorKind) {
    // Only Rust can safely follow a cyclic playlist.
    if kind != ErrorKind::MalformedMedia {
        for id in ["0", "11", "15"] {
            check_reference_rejects(path, id);
        }
    }
    assert_eq!(game_info(path).unwrap_err().kind(), kind);
    assert_eq!(generate_hash(path).unwrap_err().kind(), kind);
    for (platform, _) in SYSTEMS {
        assert_eq!(
            game_info_with_platform(path, platform).unwrap_err().kind(),
            kind
        );
        assert_eq!(
            generate_hash_with_platform(path, platform)
                .unwrap_err()
                .kind(),
            kind
        );
    }
}

#[test]
fn missing_or_invalid_inputs_never_hash_as_empty_roms() {
    let tree = TempTree::new();
    for (platform, extension) in SYSTEMS {
        let empty = tree.file(format!("empty.{extension}"), b"");
        let expected = raw_info(platform, b"");
        check_auto(&empty, &expected);
        check_explicit(&empty, &expected);

        let missing = tree.root().join(format!("missing.{extension}"));
        check_rejected(&missing, ErrorKind::Io);
        let directory = tree.dir(&format!("folder.{extension}"));
        assert!(game_info(&directory).is_err());
        assert!(generate_hash_with_platform(&directory, platform).is_err());
    }

    check_rejected(&tree.file("empty.m3u", b""), ErrorKind::MissingContent);
    let cycle = tree.file("first.m3u", b"second.m3u\n");
    tree.file("second.m3u", b"first.m3u\n");
    check_rejected(&cycle, ErrorKind::MalformedMedia);
}

#[test]
fn playlist_uses_only_the_first_entry_and_keeps_explicit_selection() {
    let tree = TempTree::new();
    let bytes = b"\0PBPraw image";
    for (platform, extension) in SYSTEMS {
        let name = format!("roms/first.{extension}");
        tree.file(&name, bytes);
        let list = tree.file(
            "games.M3U",
            format!("#EXTM3U\r\n{name} \r\nmissing.gg\n").as_bytes(),
        );
        check_auto(&list, &raw_info(platform, bytes));
        for (forced, _) in SYSTEMS {
            check_explicit(&list, &raw_info(forced, bytes));
        }

        let missing = tree.file(
            "games.m3u",
            format!("missing.{extension}\n{name}\n").as_bytes(),
        );
        check_rejected(&missing, ErrorKind::Io);
    }
}

#[test]
fn nested_playlists_resolve_each_directory_and_keep_explicit_selection() {
    let tree = TempTree::new();
    let bytes = b"NES\x1a0123456789abpayload";
    tree.file("roms/first.bin", bytes);
    tree.file("roms/second.gg", b"decoy");
    let outer = tree.file("games.m3u", b"lists/inner.M3U\nroms/second.gg\n");
    for (platform, extension) in SYSTEMS {
        let name = format!("roms/first.{extension}");
        tree.file(&name, bytes);
        tree.file(
            "lists/inner.M3U",
            format!("../{name}\n../roms/second.gg\n").as_bytes(),
        );
        check_auto(&outer, &raw_info(platform, bytes));
    }

    tree.file("lists/inner.M3U", b"../roms/first.bin\n../roms/second.gg\n");
    for (platform, _) in SYSTEMS {
        check_explicit(&outer, &raw_info(platform, bytes));
    }
    tree.file(
        "lists/inner.M3U",
        b"../roms/missing.bin\n../roms/second.gg\n",
    );
    check_rejected(&outer, ErrorKind::Io);
}

#[test]
fn playlist_scans_only_the_first_1023_bytes() {
    let tree = TempTree::new();
    for (platform, extension) in SYSTEMS {
        let name = format!("first.{extension}");
        tree.file(&name, b"cartridge");
        // The final character of the filename is the last byte in the window.
        let inside = format!("{}\n{name}\n", "#".repeat(1022 - name.len()));
        let path = tree.file("inside.m3u", inside.as_bytes());
        let expected = raw_info(platform, b"cartridge");
        check_auto(&path, &expected);
        check_explicit(&path, &expected);

        let outside = format!("{}\n{name}\n", "#".repeat(1022));
        let path = tree.file("outside.m3u", outside.as_bytes());
        check_rejected(&path, ErrorKind::MissingContent);
    }
}

#[test]
fn identity_stops_at_64_mib_but_crc32_includes_the_tail() {
    const LIMIT: u64 = 64 * 1024 * 1024;
    for (platform, extension) in SYSTEMS {
        let rom = write_bytes(extension, &[]);
        // One marker inside the cap and 17 bytes beyond it, on a sparse file.
        rom.overwrite(LIMIT - 1, &[0x7f; 18]);
        let expected = GameInfo {
            platform: Some(platform),
            serial: None,
            identity_md5: "43d04384a2a9dc10a01de7e82c363488".into(),
            file_crc32: Some("beb64e07".into()),
            file_md5: None,
        };
        check_auto(rom.path(), &expected);
        check_explicit(rom.path(), &expected);

        // Mutate the first two excluded bytes separately, then append a byte.
        for (offset, crc32) in [
            (LIMIT, "95fa4692"),
            (LIMIT + 1, "6da84128"),
            (LIMIT + 17, "7f08cf8a"),
        ] {
            rom.overwrite(offset, &[0x42]);
            let info = game_info(rom.path()).unwrap();
            assert_eq!(info.identity_md5, expected.identity_md5, "{offset}");
            assert_eq!(info.file_crc32.as_deref(), Some(crc32), "{offset}");
        }

        rom.overwrite(LIMIT - 1, &[0x42]);
        let changed = game_info_with_platform(rom.path(), platform).unwrap();
        assert_eq!(changed.identity_md5, "7c0c7cc92b19e51efc515c4d8c50fe44");
        assert_eq!(changed.file_crc32.as_deref(), Some("7de512ab"));
    }
}

#[test]
fn cli_hashes_both_extensions_and_explicit_bin_dumps() {
    for (platform, extension) in SYSTEMS {
        for (suffix, args) in [
            (extension, &[][..]),
            ("bin", &["--platform", platform.slug()][..]),
        ] {
            let rom = write_bytes(suffix, b"NES\x1a0123456789abpayload");
            let output = Command::new(env!("CARGO_BIN_EXE_game-anatomy"))
                .args(args)
                .arg(rom.path())
                .output()
                .unwrap();
            assert!(output.status.success(), "{:?}", output.stderr);
            assert_eq!(output.stdout, b"86f4695276a2fc7938bf187d57415b69\n");
        }
    }
}
