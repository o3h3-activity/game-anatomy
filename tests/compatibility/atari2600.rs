use std::path::Path;
use std::process::Command;

use game_anatomy::{
    ErrorKind, GameInfo, Platform, game_info, game_info_with_platform, generate_hash,
    generate_hash_with_platform,
};
use md5::{Digest, Md5};

use super::{check_reference, check_reference_rejects, upstream};
use crate::common::{TempTree, write_bytes};

const ATARI: Platform = Platform::Atari2600;

fn raw_info(bytes: &[u8]) -> GameInfo {
    GameInfo {
        platform: Some(ATARI),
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
    check_reference(path, "25", &expected.identity_md5);
    assert_eq!(
        generate_hash_with_platform(path, ATARI).unwrap(),
        expected.identity_md5
    );
    assert_eq!(&game_info_with_platform(path, ATARI).unwrap(), expected);
}

fn check_a26(bytes: &[u8]) {
    let rom = write_bytes("A26", bytes);
    check_auto(rom.path(), &raw_info(bytes));
}

#[test]
fn upstream_full_file() {
    // rcheevos test/hash/test_rc_hash_rom.c: test_hash_full_file, console 25.
    let image = upstream::generic_file(2048);
    let expected = "02c3f2fa186388ba8eede9147fb431c4";
    let info = raw_info(&image);
    assert_eq!(info.identity_md5, expected);

    let tree = TempTree::new();
    let bin = tree.file("test.bin", &image);
    check_explicit(&bin, &info);
    check_reference(&bin, "0", expected);

    // The C iterator selects a hash algorithm, not a console. Only .a26
    // identifies Atari 2600 unambiguously in the platform-aware API.
    assert!(game_info(&bin).is_err());
    assert!(generate_hash(&bin).is_err());
    let rom = tree.file("test.a26", &image);
    check_auto(&rom, &info);
    check_explicit(&rom, &info);
}

#[test]
fn cartridge_sizes_hash_every_byte_without_normalization() {
    // Reuse published full-file vectors from the other raw consoles in
    // test_rc_hash_rom.c where available. The 2 KiB case is above.
    for (kib, golden) in [
        (1, None),
        (4, Some("572686c3a073162e4ec6eff86e6f6e3a")),
        (8, Some("ce1127f881b40ce6a67ecefba50e2835")),
        (12, None),
        (16, Some("455f07d8500f3fabc54906737866167f")),
        (24, None),
        (32, Some("6a2305a2b6675a97ff792709be1ca857")),
        (64, Some("8e6576cd5c21e44e0bbfc4480577b040")),
        (128, Some("a0f425b23200568132ba76b2405e3933")),
        (256, None),
        (512, Some("68f0f13b598e0b66461bc578375c3888")),
    ] {
        let image = upstream::generic_file(kib * 1024);
        let expected = raw_info(&image);
        if let Some(md5) = golden {
            assert_eq!(expected.identity_md5, md5, "{kib} KiB");
        }
        let rom = write_bytes("a26", &image);
        check_auto(rom.path(), &expected);
        check_explicit(rom.path(), &expected);
    }
}

#[test]
fn a26_preserves_short_inputs_foreign_headers_and_mirrored_banks() {
    let mirrored = upstream::generic_file(2048).repeat(2);
    for bytes in [
        &b""[..],
        b"abc",
        b"\0PBPraw image",
        b"NES\x1a0123456789abpayload",
        &mirrored,
    ] {
        check_a26(bytes);
    }
}

#[test]
fn bank_order_and_duplicate_banks_affect_identity() {
    for layout in ["A", "AA", "AB", "BA", "ABAB", "AABB", "ABCD", "DCBA"] {
        let bytes: Vec<_> = layout
            .bytes()
            .flat_map(|bank| std::iter::repeat_n(bank, 4096))
            .collect();
        check_a26(&bytes);
    }
}

#[test]
fn mutations_and_trailing_padding_are_part_of_the_rom() {
    let mut image = upstream::generic_file(8192);
    let size = image.len();
    check_a26(&image);
    for index in [0, 4095, 4096, size - 1] {
        image[index] ^= 0xff;
        check_a26(&image);
        image[index] ^= 0xff;
    }
    for tail in [&[0][..], &[0xff], &[0; 128], &[0x5a; 4096]] {
        image.extend_from_slice(tail);
        check_a26(&image);
        image.truncate(size);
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
            check_a26(&image[..size]);
        }
    }
}

#[test]
fn explicit_atari_selection_overrides_filename_and_magic() {
    let tree = TempTree::new();
    let mut copier_rom = upstream::generic_file(512 + 32768);
    copier_rom[..512].fill(0);
    for (name, bytes) in [
        ("game", &b"raw"[..]),
        ("game.bin", b"NES\x1a0123456789abpayload"),
        ("game.rom", b"raw"),
        ("game.img", b"raw"),
        ("game.nes", b"NES\x1a0123456789abpayload"),
        ("game.pbp", b"\0PBPraw image"),
        ("game.smc", &copier_rom),
        ("game.z64", b"\x37\x80\x40\x12swapped!"),
        ("game.zip", b"raw archive bytes"),
    ] {
        check_explicit(&tree.file(name, bytes), &raw_info(bytes));
    }
}

#[test]
fn atari2600_never_applies_atari7800_header_rules() {
    let mut image = upstream::generic_file(128 + 4096);
    image[1..10].copy_from_slice(b"ATARI7800");
    check_a26(&image);

    let rom = write_bytes("a78", &image);
    check_explicit(rom.path(), &raw_info(&image));
    let payload_hash = hex::encode(Md5::digest(&image[128..]));
    check_reference(rom.path(), "51", &payload_hash);
    check_reference(rom.path(), "0", &payload_hash);
}

#[test]
fn playlist_uses_the_first_entry_and_respects_explicit_selection() {
    let tree = TempTree::new();
    let bytes = b"NES\x1a0123456789abpayload";
    let expected = raw_info(bytes);
    tree.file("roms/game.a26", bytes);
    tree.file("roms/game.nes", bytes);
    let auto = tree.file("auto.M3U", b"#EXTM3U\r\nroms/game.a26 \r\nmissing.a26\n");
    let forced = tree.file("forced.m3u", b"roms/game.nes\nmissing.a26\n");
    let missing = tree.file("missing.m3u", b"missing.a26\nroms/game.a26\n");

    check_auto(&auto, &expected);
    check_explicit(&forced, &expected);

    check_reference_rejects(&missing, "25");
    assert_eq!(
        generate_hash_with_platform(&missing, ATARI)
            .unwrap_err()
            .kind(),
        ErrorKind::Io
    );
}

#[test]
fn nested_playlists_resolve_each_directory_and_keep_explicit_selection() {
    let tree = TempTree::new();
    let image = upstream::generic_file(4096);
    tree.file("roms/first.bin", &image);
    tree.file("roms/second.a26", b"decoy");
    tree.file(
        "lists/inner.M3U",
        b"../roms/first.bin\n../roms/second.a26\n",
    );
    let outer = tree.file("games.m3u", b"lists/inner.M3U\nroms/second.a26\n");
    check_explicit(&outer, &raw_info(&image));

    tree.file("lists/inner.M3U", b"../missing.bin\n../roms/second.a26\n");
    check_reference_rejects(&outer, "25");
    assert_eq!(
        game_info_with_platform(&outer, ATARI).unwrap_err().kind(),
        ErrorKind::Io
    );
}

#[test]
fn hidden_playlist_name_resolves_the_rom_in_both_modes() {
    let tree = TempTree::new();
    tree.file("first.a26", b"cartridge bytes");
    let playlist = tree.file(".M3U", b"first.a26\n");
    let expected = raw_info(b"cartridge bytes");
    check_auto(&playlist, &expected);
    check_explicit(&playlist, &expected);
}

#[test]
fn missing_or_invalid_inputs_never_hash_as_empty_roms() {
    let tree = TempTree::new();
    let missing = tree.root().join("missing.a26");
    let empty = tree.file("empty.m3u", b"");
    for (path, kind) in [
        (&missing, ErrorKind::Io),
        (&empty, ErrorKind::MissingContent),
    ] {
        check_reference_rejects(path, "0");
        assert_eq!(game_info(path).unwrap_err().kind(), kind);
        assert_eq!(generate_hash(path).unwrap_err().kind(), kind);
    }
    let bin = tree.root().join("missing.bin");
    for (path, kind) in [(&bin, ErrorKind::Io), (&empty, ErrorKind::MissingContent)] {
        check_reference_rejects(path, "25");
        assert_eq!(
            game_info_with_platform(path, ATARI).unwrap_err().kind(),
            kind
        );
        assert_eq!(
            generate_hash_with_platform(path, ATARI).unwrap_err().kind(),
            kind
        );
    }

    let directory = tree.dir("folder.a26");
    assert!(game_info(&directory).is_err());
    assert!(generate_hash_with_platform(&directory, ATARI).is_err());

    // The C playlist reader recurses without cycle detection.
    let cycle = tree.file("first.m3u", b"second.m3u\n");
    tree.file("second.m3u", b"first.m3u\n");
    assert_eq!(
        game_info_with_platform(&cycle, ATARI).unwrap_err().kind(),
        ErrorKind::MalformedMedia
    );
}

#[test]
fn identity_stops_at_64_mib_but_crc32_includes_the_tail() {
    const LIMIT: u64 = 64 * 1024 * 1024;
    let rom = write_bytes("a26", &[]);
    // Sparse prefix with a marker just inside the cap and 17 bytes beyond it.
    rom.overwrite(LIMIT - 1, &[0x7f; 18]);
    let expected = "43d04384a2a9dc10a01de7e82c363488";
    check_reference(rom.path(), "25", expected);
    assert_eq!(generate_hash(rom.path()).unwrap(), expected);
    let mut info = game_info(rom.path()).unwrap();
    assert_eq!(info.identity_md5, expected);
    assert_eq!(info.file_crc32.as_deref(), Some("beb64e07"));

    // Mutate the first excluded byte, a later one, then append a new byte.
    for offset in [LIMIT, LIMIT + 1, LIMIT + 17] {
        rom.overwrite(offset, &[0x42]);
        let next = game_info(rom.path()).unwrap();
        assert_eq!(next.identity_md5, expected);
        assert_ne!(next.file_crc32, info.file_crc32);
        info = next;
    }

    rom.overwrite(LIMIT - 1, &[0x42]);
    let changed = game_info(rom.path()).unwrap();
    assert_ne!(changed.identity_md5, expected);
    assert_ne!(changed.file_crc32, info.file_crc32);
    check_reference(rom.path(), "25", &changed.identity_md5);
}

#[test]
fn cli_hashes_a26_and_explicit_bin_as_raw_bytes() {
    let tree = TempTree::new();
    for (name, args) in [
        ("game.A26", &[][..]),
        ("game.bin", &["--platform", "atari2600"][..]),
    ] {
        let rom = tree.file(name, b"NES\x1a0123456789abpayload");
        let output = Command::new(env!("CARGO_BIN_EXE_game-anatomy"))
            .args(args)
            .arg(rom)
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        assert_eq!(output.stdout, b"86f4695276a2fc7938bf187d57415b69\n");
    }
}
