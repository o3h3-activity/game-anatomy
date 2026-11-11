use std::fs::OpenOptions;

use super::check_reference;
use crate::common::{file_crc32, write_bytes};
use game_anatomy::{GameInfo, Platform, game_info, game_info_with_platform, generate_hash};

#[test]
fn img_fallback_keeps_header_bytes_without_inferring_a_console() {
    let cases: &[(&[u8], &str)] = &[
        (
            b"NES\x1a0123456789abpayload",
            "86f4695276a2fc7938bf187d57415b69",
        ),
        (b"\0PBPraw image", "a56232bcbaabce1b1d343d1c8f9b70c8"),
    ];

    for &(bytes, expected) in cases {
        let image = write_bytes("ImG", bytes);
        check_reference(image.path(), "0", expected);

        assert_eq!(
            game_info(image.path()).unwrap(),
            GameInfo {
                platform: "unknown",
                serial: None,
                identity_md5: expected.into(),
                file_crc32: None,
                retroachievements_platform_id: 0,
            }
        );
    }
}

#[test]
fn img_fallback_caps_input_at_64_mib_without_skipping_the_last_byte() {
    let limit = 64 * 1024 * 1024;
    let image = write_bytes("img", &[]);
    OpenOptions::new()
        .write(true)
        .open(image.path())
        .unwrap()
        .set_len(limit + 17)
        .unwrap();

    image.overwrite(limit - 1, &[0x7f; 18]);
    let expected = "43d04384a2a9dc10a01de7e82c363488";

    check_reference(image.path(), "0", expected);
    assert_eq!(generate_hash(image.path()).unwrap(), expected);
}

#[test]
fn img_fallback_hashes_empty_files_but_does_not_mask_explicit_errors() {
    let image = write_bytes("img", &[]);
    let expected = "d41d8cd98f00b204e9800998ecf8427e";

    check_reference(image.path(), "0", expected);
    assert_eq!(generate_hash(image.path()).unwrap(), expected);
    assert!(game_info_with_platform(image.path(), Platform::NintendoDs).is_err());
}

#[test]
fn img_fallback_does_not_override_explicit_ds_selection() {
    let mut bytes = [0; 512];
    bytes[..5].copy_from_slice(b"IMGDS");
    let image = write_bytes("img", &bytes);
    let generic = "7137da5537f87069fb76bac6c210005f";
    let ds = "b16e253754c242c3b24eff6716e73ce7";

    check_reference(image.path(), "0", generic);
    check_reference(image.path(), "18", ds);
    assert_eq!(generate_hash(image.path()).unwrap(), generic);

    assert_eq!(
        game_info_with_platform(image.path(), Platform::NintendoDs).unwrap(),
        GameInfo {
            platform: "nds",
            serial: None,
            identity_md5: ds.into(),
            file_crc32: Some(file_crc32(image.path())),
            retroachievements_platform_id: 18,
        }
    );
}
