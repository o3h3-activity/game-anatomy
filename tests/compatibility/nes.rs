use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::path::Path;

use super::check_reference;
use crate::common::{TempFixture, file_crc32, file_md5, write_bytes};
use game_anatomy::{GameInfo, Platform, game_info, game_info_with_platform, generate_hash};

const HEADER_BYTES: u64 = 16;
const MAX_FILE_MD5_BYTES: u64 = 16 * 1024 * 1024;

fn header(magic: &[u8; 4]) -> [u8; 16] {
    let mut bytes = [0; 16];
    bytes[..4].copy_from_slice(magic);

    bytes
}

fn payload() -> Vec<u8> {
    (0..=255).cycle().take(24 * 1024).collect()
}

/// Whether a directly named fixture is an iNES-headered dump within the whole-file MD5 cap.
fn file_md5_eligible(path: &Path) -> bool {
    let size = fs::metadata(path).unwrap().len();
    let mut magic = [0; 4];
    let headered = File::open(path).unwrap().read_exact(&mut magic).is_ok() && magic == *b"NES\x1a";

    headered && size > HEADER_BYTES && size <= MAX_FILE_MD5_BYTES
}

fn check_hash(path: &Path, expected: &str) {
    assert_eq!(
        game_info_with_platform(path, Platform::NintendoEntertainmentSystem).unwrap(),
        GameInfo {
            platform: Some(Platform::NintendoEntertainmentSystem),
            serial: None,
            identity_md5: expected.into(),
            file_crc32: Some(file_crc32(path)),
            file_md5: file_md5_eligible(path).then(|| file_md5(path)),
        }
    );

    check_reference(path, "7", expected);
}

/// A headered iNES ROM of exactly `size` bytes, zero-filled up to a trailing marker.
fn sized_cartridge(size: u64) -> TempFixture {
    let image = write_bytes("nes", &header(b"NES\x1a"));
    OpenOptions::new()
        .write(true)
        .open(image.path())
        .unwrap()
        .set_len(size)
        .unwrap();

    image.overwrite(size - 4, b"tail");

    image
}

fn nes_info(path: &Path) -> GameInfo {
    game_info_with_platform(path, Platform::NintendoEntertainmentSystem).unwrap()
}

#[test]
fn nes_headers_do_not_change_the_payload_hash() {
    let mut ines = header(b"NES\x1a");
    ines[4] = 1;
    ines[5] = 1;
    let mut nes2 = [0xff; 16];
    nes2[..4].copy_from_slice(b"NES\x1a");
    nes2[7] = 8;

    // The reference does not validate declared ROM sizes or mapper metadata.
    for fields in [ines, nes2, header(b"FDS\x1a")] {
        let mut bytes = fields.to_vec();
        bytes.extend(payload());
        let image = write_bytes("bin", &bytes);
        let expected = "967bb8b5e6ef3d6cb034dc334f47c1b4";

        check_hash(image.path(), expected);

        let info = game_info(image.path()).unwrap();

        assert_eq!(info.platform, Some(Platform::NintendoEntertainmentSystem));
        assert_eq!(info.identity_md5, expected);
        assert_eq!(info.file_crc32, Some(file_crc32(image.path())));
    }
}

#[test]
fn fds_code_belongs_to_the_disk_info_block_not_an_ines_cartridge() {
    let mut side = [0; 56];
    side[..20].copy_from_slice(b"\x01*NINTENDO-HVC*\x01ZEL ");

    let mut wrapped = header(b"FDS\x1a").to_vec();
    wrapped.extend_from_slice(&side);

    let raw = write_bytes("fds", &side);
    let headered = write_bytes("bin", &wrapped);
    let hash = generate_hash(raw.path()).unwrap();

    for path in [raw.path(), headered.path()] {
        let info = game_info(path).unwrap();

        assert_eq!(info.serial.as_deref(), Some("ZEL"));
        assert_eq!(info.identity_md5, hash);
        assert_eq!(info.file_md5, None);
    }

    headered.overwrite(0, b"NES\x1a");
    assert_eq!(nes_info(headered.path()).serial, None);

    raw.overwrite(1, b"?");
    assert_eq!(nes_info(raw.path()).serial, None);
}

#[test]
fn nes_hash_includes_trainers_and_trailing_data() {
    let mut bytes = header(b"NES\x1a").to_vec();
    bytes[4] = 1;
    bytes[5] = 1;
    bytes[6] = 4;
    bytes.extend_from_slice(&[0x73; 512]);
    bytes.extend(payload());
    bytes.extend_from_slice(b"trailing bytes");
    let image = write_bytes("nes", &bytes);
    check_hash(image.path(), "ba266732e2cb665a13f36866a23e6de2");
}

#[test]
fn nes_headerless_roms_need_a_hint_or_explicit_selection() {
    let expected = "221994040b14294bdf7fbc128e66633c";

    for extension in ["nes", "NES", "FdS", "rom"] {
        let image = write_bytes(extension, &[b'a'; 8192]);
        check_hash(image.path(), expected);

        if extension == "rom" {
            assert!(generate_hash(image.path()).is_err());
        } else {
            check_reference(image.path(), "0", expected);
            assert_eq!(
                game_info(image.path()).unwrap().platform,
                Some(Platform::NintendoEntertainmentSystem)
            );
            assert_eq!(generate_hash(image.path()).unwrap(), expected);
        }
    }
}

#[test]
fn nes_only_strips_a_header_when_more_than_sixteen_bytes_are_present() {
    let mut one_byte = header(b"NES\x1a").to_vec();
    one_byte.push(b'Z');

    for (bytes, expected) in [
        (vec![], "d41d8cd98f00b204e9800998ecf8427e"),
        (b"NES\x1a".to_vec(), "2860f6381e5ee80e557acc132afb4d7b"),
        (
            header(b"NES\x1a").to_vec(),
            "8751db7637d81c6d2b7dcdc2b6e8c455",
        ),
        (
            header(b"FDS\x1a").to_vec(),
            "c63553acb645cf6bff048ec4ada5c2a1",
        ),
        (one_byte, "21c2e59531c8710156d34a3c30ac81d5"),
    ] {
        let image = write_bytes("nes", &bytes);
        check_hash(image.path(), expected);
    }
}

#[test]
fn nes_caps_input_before_removing_the_header() {
    let limit = 64 * 1024 * 1024;

    for (prefix, expected) in [
        (header(b"NES\x1a"), "a7c1d95c223911f64cc2cc4ce0b750ae"),
        ([0; 16], "7f614da9329cd3aebf59b91aadc30bf0"),
    ] {
        let image = write_bytes("nes", &prefix);
        OpenOptions::new()
            .write(true)
            .open(image.path())
            .unwrap()
            .set_len(limit + 17)
            .unwrap();

        image.overwrite(limit, &[0x69; 17]);

        // The identity MD5 stops at the cap; the file CRC32 must cover the 17 bytes past it.
        check_hash(image.path(), expected);
    }
}

#[test]
fn nes_selection_follows_playlists_and_does_not_override_explicit_platforms() {
    let image = write_bytes("NES", &[b'a'; 8192]);

    let playlist = write_bytes(
        "m3u",
        format!("# first game\n{}\nignored.nes\n", image.path().display()).as_bytes(),
    );

    let expected = "221994040b14294bdf7fbc128e66633c";
    check_reference(playlist.path(), "0", expected);
    let info = game_info(playlist.path()).unwrap();

    assert_eq!(info.platform, Some(Platform::NintendoEntertainmentSystem));
    assert_eq!(info.identity_md5, expected);

    let snes = game_info_with_platform(image.path(), Platform::SuperNintendo).unwrap();
    assert_eq!(snes.platform, Some(Platform::SuperNintendo));
    assert_eq!(snes.retroachievements_platform_id(), 3);
    assert!(game_info_with_platform(image.path(), Platform::PlayStation).is_err());

    let hinted_snes = write_bytes("sfc", &[b'a'; 8192]);
    check_hash(hinted_snes.path(), "221994040b14294bdf7fbc128e66633c");
}

#[test]
fn snes_hints_outrank_nes_header_magic() {
    let mut bytes = header(b"NES\x1a").to_vec();
    bytes.extend(payload());
    // 24,592 bytes: no SNES copier header is skipped, so the whole file is hashed.
    let expected = "86b5086487d6991671a1f2e6fed01f44";

    for extension in ["sfc", "SMC"] {
        let image = write_bytes(extension, &bytes);
        check_reference(image.path(), "0", expected);

        let info = game_info(image.path()).unwrap();

        assert_eq!(info.platform, Some(Platform::SuperNintendo));
        assert_eq!(info.identity_md5, expected);
        check_hash(image.path(), "967bb8b5e6ef3d6cb034dc334f47c1b4");
    }
}

#[test]
fn nes_hints_do_not_override_pbp_magic() {
    let mut bytes = vec![b'B'; 1024];
    bytes[..4].copy_from_slice(b"\0PBP");
    let image = write_bytes("nes", &bytes);

    let info = game_info(image.path()).unwrap();

    assert_eq!(info.platform, Some(Platform::PlayStationPortable));
    assert_eq!(info.identity_md5, "67c125036bf47ede8ce642c05f304fb0");
    assert!(game_info_with_platform(image.path(), Platform::NintendoEntertainmentSystem).is_err());
}

#[test]
fn nes_file_md5_covers_every_byte_of_a_standalone_headered_rom() {
    let mut bytes = header(b"NES\x1a").to_vec();
    bytes[4] = 8;
    bytes[6] = 4;
    bytes.extend_from_slice(&[0x73; 512]);
    // Several read chunks, ending mid-chunk.
    bytes.extend((0..=255).cycle().take(3 * 64 * 1024 + 7));
    bytes.extend_from_slice(b"trailing bytes");
    let image = write_bytes("nes", &bytes);
    let whole = file_md5(image.path());

    let info = game_info(image.path()).unwrap();

    assert_eq!(info.platform, Some(Platform::NintendoEntertainmentSystem));
    assert_eq!(info.file_md5.as_deref(), Some(whole.as_str()));
    assert_eq!(nes_info(image.path()).file_md5, Some(whole.clone()));

    // The identity MD5 still skips the 16-byte header, so the digests differ.
    let identity = write_bytes("bin", &bytes[HEADER_BYTES as usize..]);

    assert_eq!(info.identity_md5, file_md5(identity.path()));
    assert_ne!(info.identity_md5, whole);
    assert_eq!(generate_hash(image.path()).unwrap(), info.identity_md5);
}

#[test]
fn nes_header_bytes_change_the_file_md5_but_not_the_identity() {
    let mut original = header(b"NES\x1a").to_vec();
    original[4] = 1;
    original.extend(payload());
    let mut edited = original.clone();
    edited[7] = 8;
    edited[15] = 0xff;
    let original = write_bytes("nes", &original);
    let edited = write_bytes("nes", &edited);

    let original_info = game_info(original.path()).unwrap();
    let edited_info = game_info(edited.path()).unwrap();

    assert_eq!(original_info.identity_md5, edited_info.identity_md5);
    assert_eq!(original_info.file_md5, Some(file_md5(original.path())));
    assert_eq!(edited_info.file_md5, Some(file_md5(edited.path())));
    assert_ne!(original_info.file_md5, edited_info.file_md5);
}

#[test]
fn nes_file_md5_is_reported_up_to_sixteen_mebibytes_inclusive() {
    let at_cap = sized_cartridge(MAX_FILE_MD5_BYTES);
    let info = nes_info(at_cap.path());

    assert_eq!(info.file_md5, Some(file_md5(at_cap.path())));

    let over_cap = sized_cartridge(MAX_FILE_MD5_BYTES + 1);
    let info = nes_info(over_cap.path());

    assert_eq!(info.file_md5, None);
    // Identity hashing and the existing whole-file CRC32 are unaffected by the cap.
    assert_eq!(info.file_crc32, Some(file_crc32(over_cap.path())));
    assert_eq!(game_info(over_cap.path()).unwrap().file_md5, None);
}

#[test]
fn nes_file_md5_requires_a_complete_ines_header() {
    let mut invalid = header(b"NES\x1b");
    invalid[4] = 1;

    for (extension, prefix) in [
        ("nes", &b""[..]),
        ("nes", &header(b"FDS\x1a")[..]),
        ("fds", &header(b"FDS\x1a")[..]),
        ("nes", &invalid[..]),
        ("nes", &header(b"nes\x1a")[..]),
        ("nes", &header(b"\x1aSEN")[..]),
    ] {
        let mut bytes = prefix.to_vec();
        bytes.extend(payload());
        let image = write_bytes(extension, &bytes);

        assert_eq!(nes_info(image.path()).file_md5, None, "{prefix:?}");
        assert_eq!(
            game_info(image.path()).unwrap().file_md5,
            None,
            "{prefix:?}"
        );
    }

    // A header with no payload, or a truncated header, is not a headered ROM.
    for bytes in [&header(b"NES\x1a")[..], &b"NES\x1a"[..], &b""[..]] {
        let image = write_bytes("nes", bytes);

        assert_eq!(nes_info(image.path()).file_md5, None, "{bytes:?}");
    }
}

#[test]
fn nes_file_md5_is_omitted_for_playlist_entries_and_generic_images() {
    let mut bytes = header(b"NES\x1a").to_vec();
    bytes.extend(payload());
    let image = write_bytes("nes", &bytes);
    assert!(game_info(image.path()).unwrap().file_md5.is_some());

    let playlist = write_bytes("m3u", format!("{}\n", image.path().display()).as_bytes());
    let listed = game_info(playlist.path()).unwrap();
    assert_eq!(listed.platform, Some(Platform::NintendoEntertainmentSystem));
    assert_eq!(listed.file_md5, None);
    assert_eq!(nes_info(playlist.path()).file_md5, None);

    // Selected as SNES, the same standalone file reports its whole-file MD5 too.
    let snes = game_info_with_platform(image.path(), Platform::SuperNintendo).unwrap();
    assert_eq!(snes.file_md5, Some(file_md5(image.path())));

    let hinted_snes = write_bytes("sfc", &bytes);
    let info = game_info(hinted_snes.path()).unwrap();
    assert_eq!(info.platform, Some(Platform::SuperNintendo));
    assert_eq!(info.file_md5, Some(file_md5(hinted_snes.path())));

    let generic = write_bytes("img", &bytes);
    let info = game_info(generic.path()).unwrap();
    assert_eq!(info.platform, None);
    assert_eq!(info.file_md5, None);
}
