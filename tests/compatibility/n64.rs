use super::check_reference;
use crate::common::{TempTree, write_bytes};
use game_anatomy::{
    ErrorKind, GameInfo, Platform, game_info, generate_hash, generate_hash_with_platform,
};

// The 64-byte cartridge and disk headers in rcheevos test/hash/test_rc_hash_rom.c.
const Z64: &str = concat!(
    "803712400000000f8024600000001444635a2bff8b0223260000000000000000",
    "5355504552204d4152494f203634202020202020000000000000004e534d4500",
);
const V64: &str = concat!(
    "3780401200000f0024800060000044145a63ff2b028b26230000000000000000",
    "555345502052414d4952204f34362020202020200000000000004e004d530045",
);
const N64: &str = concat!(
    "401237800f0000000060248044140000ff2b5a632623028b0000000000000000",
    "45505553414d2052204f49522020343620202020000000004e00000000454d53",
);
const NDD: &str = concat!(
    "e848d316101300450c1824303c4854606c7884909ca8b4c0ffffffff80025c00",
    "10161c22282a31323a40464c040c141c242c343c444c545c040c141c242c343c",
);
const CART_MD5: &str = "06096d7ce21cb6bcde38391534c4eb91";

#[test]
fn upstream_n64_headers_select_byte_order_independently_of_filename() {
    for (ext, header, expected, crc, serial) in [
        ("z64", Z64, CART_MD5, "d14dd308", Some("NSME")),
        ("v64", V64, CART_MD5, "8e8d0880", Some("NSME")),
        ("n64", N64, CART_MD5, "81fe4cee", Some("NSME")),
        ("n64", Z64, CART_MD5, "d14dd308", Some("NSME")),
        ("z64", N64, CART_MD5, "81fe4cee", Some("NSME")),
        (
            "ndd",
            NDD,
            "a698b32a52970d8a52a5a52c83acc2a9",
            "9237939d",
            None,
        ),
    ] {
        let rom = write_bytes(ext, &hex::decode(header).unwrap());

        check_reference(rom.path(), "0", expected);
        assert_eq!(generate_hash(rom.path()).unwrap(), expected);
        assert_eq!(
            game_info(rom.path()).unwrap(),
            GameInfo {
                platform: Some(Platform::Nintendo64),
                identity_md5: expected.into(),
                file_crc32: Some(crc.into()),
                file_md5: None,
                serial: serial.map(str::to_owned),
            }
        );
    }
}

#[test]
fn disk_id_comes_from_the_disk_blocks_not_the_cartridge_offset() {
    const BLOCK_BYTES: u64 = 0x4d08;
    let rom = write_bytes("ndd", &hex::decode(NDD).unwrap());

    rom.overwrite(0x3b, b"NSME");
    assert_eq!(game_info(rom.path()).unwrap().serial, None);

    // Block 15 supplies the backup ID only while block 14 is blank.
    rom.overwrite(15 * BLOCK_BYTES, b"DMPJ");
    assert_eq!(
        game_info(rom.path()).unwrap().serial.as_deref(),
        Some("DMPJ")
    );

    rom.overwrite(14 * BLOCK_BYTES, b"EFZJ");
    let info = game_info(rom.path()).unwrap();

    assert_eq!(info.serial.as_deref(), Some("EFZJ"));
    assert_eq!(info.identity_md5, generate_hash(rom.path()).unwrap());
}

#[test]
fn explicit_n64_selection_normalizes_the_first_playlist_entry() {
    let tree = TempTree::new();
    tree.file("first.v64", &hex::decode(V64).unwrap());
    let playlist = tree.file("cartridges.m3u", b"first.v64\nmissing.n64\n");
    check_reference(&playlist, "2", CART_MD5);
    assert_eq!(
        generate_hash_with_platform(&playlist, Platform::Nintendo64).unwrap(),
        CART_MD5
    );
}

#[test]
fn unknown_extension_requires_full_cartridge_magic() {
    for header in [Z64, V64, N64] {
        let rom = write_bytes("rom", &hex::decode(header).unwrap());
        check_reference(rom.path(), "2", CART_MD5);
        assert_eq!(game_info(rom.path()).unwrap().identity_md5, CART_MD5);
    }

    for (bytes, expected) in [
        (&[0x80][..], "8d39dd7eef115ea6975446ef4082951f"),
        (
            &[0x80, 0x37, 0x12, 0x41],
            "92aaa0af97750a3c80a11b77f8cc6a00",
        ),
        (&[0x22], "b15835f133ff2e27c7cb28117bfae8f4"),
        (&[0x37, 0x80], "6b57bd4ce0836d6b4f4281ab1177cd6f"),
    ] {
        let rom = write_bytes("rom", bytes);

        assert!(generate_hash(rom.path()).is_err());
        assert_eq!(
            generate_hash_with_platform(rom.path(), Platform::Nintendo64).unwrap(),
            expected
        );
    }
}

#[test]
fn invalid_byte_order_and_incomplete_swapped_units_are_rejected() {
    // The C implementation reads outside the supplied data on empty files and
    // partial swapped units, so those cases have no reference hash to compare.
    for (bytes, kind) in [
        (&[][..], ErrorKind::TruncatedContent),
        (&[0x00, 0x37, 0x12, 0x40], ErrorKind::MalformedMedia),
        (&[0x37, 0x80, 0x40], ErrorKind::TruncatedContent),
        (&[0x40, 0x12, 0x37], ErrorKind::TruncatedContent),
        (&[0x40, 0x12], ErrorKind::TruncatedContent),
        (&[0x40], ErrorKind::TruncatedContent),
    ] {
        let rom = write_bytes("n64", bytes);

        assert_eq!(game_info(rom.path()).unwrap_err().kind(), kind);
    }
}

#[test]
fn cap_applies_to_normalized_identity_but_not_to_raw_crc32() {
    let rom = write_bytes("n64", &[0x40, 0x12, 0x37, 0x80]);
    // One last complete little-endian word before the cap; an incomplete one beyond it.
    rom.overwrite(64 * 1024 * 1024 - 4, b"\x11\x22\x33\x44ABC");
    let expected = "87ad96c3331e7f7693035c0c218a8040";
    check_reference(rom.path(), "2", expected);
    let info = game_info(rom.path()).unwrap();

    assert_eq!(info.identity_md5, expected);
    assert_eq!(info.file_crc32.as_deref(), Some("05c19538"));
}
