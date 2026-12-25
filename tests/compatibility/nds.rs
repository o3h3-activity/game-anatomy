use super::check_reference;
use crate::common::{file_crc32, write_bytes};
use game_anatomy::{
    ErrorKind, GameInfo, Platform, game_info, generate_hash, generate_hash_with_platform,
};

const ARM_LIMIT: usize = 16 * 1024 * 1024;

fn patterned(length: usize) -> Vec<u8> {
    (0..length)
        .map(|index| (index.wrapping_mul(37).wrapping_add(11) & 0xff) as u8)
        .collect()
}

fn put_u32(bytes: &mut [u8], offset: usize, value: usize) {
    bytes[offset..offset + 4].copy_from_slice(&(value as u32).to_le_bytes());
}

fn rom(
    length: usize,
    arm9_offset: usize,
    arm9_size: usize,
    arm7_offset: usize,
    arm7_size: usize,
    banner_offset: usize,
) -> Vec<u8> {
    let mut bytes = patterned(length);
    put_u32(&mut bytes, 0x20, arm9_offset);
    put_u32(&mut bytes, 0x2c, arm9_size);
    put_u32(&mut bytes, 0x30, arm7_offset);
    put_u32(&mut bytes, 0x3c, arm7_size);
    put_u32(&mut bytes, 0x68, banner_offset);

    bytes
}

fn selected_sections_rom() -> Vec<u8> {
    rom(0x1400, 0x200, 0x40, 0x350, 0x30, 0x700)
}

#[test]
fn nds_hashes_header_arm_sections_and_banner_in_reference_order() {
    let expected = "5e03551ee336bcfc7f35be92c6405ffa";
    let bytes = selected_sections_rom();

    let image = write_bytes("nds", &bytes);
    check_reference(image.path(), "18", expected);

    assert_eq!(
        game_info(image.path()).unwrap(),
        GameInfo {
            platform: Some(Platform::NintendoDs),
            serial: None,
            identity_md5: expected.into(),
            file_crc32: Some(file_crc32(image.path())),
            file_md5: None,
        }
    );

    let mut changed_selected = bytes.clone();
    changed_selected[0x205] ^= 0xff;
    let selected = write_bytes("nds", &changed_selected);
    let selected_expected = "3023b0c55242e57236f51381e947aea2";
    check_reference(selected.path(), "18", selected_expected);
    assert_eq!(generate_hash(selected.path()).unwrap(), selected_expected);

    let mut changed_excluded = bytes;
    changed_excluded[0x160..0x200].fill(0xaa);
    changed_excluded[0x400..0x500].fill(0xbb);
    changed_excluded[0x1100..].fill(0xcc);
    let excluded = write_bytes("nds", &changed_excluded);
    check_reference(excluded.path(), "18", expected);

    // Bytes excluded from the identity MD5 still change the whole-file CRC32.
    let info = game_info(excluded.path()).unwrap();

    assert_eq!(info.identity_md5, expected);
    assert_eq!(info.file_crc32, Some(file_crc32(excluded.path())));
    assert_ne!(info.file_crc32, Some(file_crc32(image.path())));
}

#[test]
fn game_code_comes_from_the_inner_ds_header() {
    let mut rom = selected_sections_rom();
    rom[0x0c..0x10].copy_from_slice(b"ADAE");

    let mut wrapped = vec![0; 512];
    wrapped[..4].copy_from_slice(&[0x2e, 0, 0, 0xea]);
    wrapped[0x0c..0x10].copy_from_slice(b"FAKE");
    wrapped[0xb0..0xb4].copy_from_slice(&[0x44, 0x46, 0x96, 0]);
    wrapped.extend_from_slice(&rom);

    for bytes in [&rom, &wrapped] {
        let image = write_bytes("nds", bytes);
        let info = game_info(image.path()).unwrap();

        assert_eq!(info.serial.as_deref(), Some("ADAE"));
        assert_eq!(info.identity_md5, generate_hash(image.path()).unwrap());
        assert_eq!(info.file_crc32, Some(file_crc32(image.path())));
    }
}

#[test]
fn nds_supercard_signature_controls_unwrapping_and_relative_offsets() {
    let expected = "5e03551ee336bcfc7f35be92c6405ffa";
    let raw = selected_sections_rom();

    let mut wrapper = vec![0; 512];
    wrapper[..4].copy_from_slice(&[0x2e, 0, 0, 0xea]);
    wrapper[0xb0..0xb4].copy_from_slice(&[0x44, 0x46, 0x96, 0]);
    wrapper.extend_from_slice(&raw);
    let wrapped = write_bytes("nds", &wrapper);
    check_reference(wrapped.path(), "18", expected);

    // The SuperCard wrapper is skipped for the identity MD5 but included in the CRC32.
    let info = game_info(wrapped.path()).unwrap();

    assert_eq!(info.identity_md5, expected);
    assert_eq!(info.file_crc32, Some(file_crc32(wrapped.path())));

    wrapper[0xb0] = 0x45;
    let not_wrapped = write_bytes("nds", &wrapper);
    let unwrapped_expected = "470bb7d570bdef81b9352009e270131f";
    check_reference(not_wrapped.path(), "18", unwrapped_expected);

    assert_eq!(
        generate_hash(not_wrapped.path()).unwrap(),
        unwrapped_expected
    );
}

#[test]
fn nds_zero_pads_short_or_missing_banners_and_honors_zero_offsets() {
    let cases = [
        (
            "short banner",
            rom(0x707, 0x200, 5, 0x220, 7, 0x700),
            "6adf472c0e77794d2fd700390ae248ee",
        ),
        (
            "missing banner",
            rom(0x230, 0x200, 5, 0x220, 7, 0x230),
            "92beada7c1ebb233eed4ec1e0ed5b337",
        ),
        (
            "banner past end of file",
            rom(0x230, 0x200, 5, 0x220, 7, 0x1000),
            "88f5c536be4adc46459676d4de53b076",
        ),
        (
            "zero banner offset",
            rom(0x230, 0x200, 5, 0x220, 7, 0),
            "3949d7abb6c425ff414e54525d57cc26",
        ),
    ];

    for (name, bytes, expected) in cases {
        let image = write_bytes("nds", &bytes);
        check_reference(image.path(), "18", expected);

        // Banner zero-padding is identity-only; the CRC32 covers just the on-disk bytes.
        let info = game_info(image.path()).unwrap();

        assert_eq!(info.identity_md5, expected, "{name}");
        assert_eq!(info.file_crc32, Some(file_crc32(image.path())), "{name}");
    }
}

#[test]
fn nds_accepts_the_arm_size_boundary_and_rejects_overflowing_sizes() {
    let boundary = rom(0x200 + ARM_LIMIT, 0x200, ARM_LIMIT, 0x200 + ARM_LIMIT, 0, 0);
    let image = write_bytes("nds", &boundary);
    let expected = "de1d1bc0f89937e152b257bbed25f8bf";
    check_reference(image.path(), "18", expected);

    assert_eq!(
        generate_hash_with_platform(image.path(), Platform::NintendoDs).unwrap(),
        expected
    );

    // Keep all declared code available so the size guard, not truncation, rejects it.
    image.overwrite(0x3c, &1_u32.to_le_bytes());
    image.overwrite((0x200 + ARM_LIMIT) as u64, &[0]);

    assert_eq!(
        generate_hash_with_platform(image.path(), Platform::NintendoDs)
            .unwrap_err()
            .kind(),
        ErrorKind::LimitExceeded
    );

    image.overwrite(0x2c, &u32::MAX.to_le_bytes());

    assert_eq!(
        generate_hash_with_platform(image.path(), Platform::NintendoDs)
            .unwrap_err()
            .kind(),
        ErrorKind::LimitExceeded
    );
}

#[test]
fn nds_rejects_truncated_headers_and_required_arm_data() {
    let platform = Platform::NintendoDs;

    let header = write_bytes("nds", &[0; 511]);

    assert_eq!(
        generate_hash_with_platform(header.path(), platform)
            .unwrap_err()
            .kind(),
        ErrorKind::TruncatedContent
    );

    let missing_arm = write_bytes("nds", &rom(512, 0x200, 1, 0x200, 0, 0));

    assert_eq!(
        generate_hash_with_platform(missing_arm.path(), platform)
            .unwrap_err()
            .kind(),
        ErrorKind::TruncatedContent
    );
}

#[test]
fn nds_hint_outranks_nes_magic_and_explicit_selection_overrides_other_hints() {
    let mut bytes = selected_sections_rom();
    bytes[..4].copy_from_slice(b"NES\x1a");
    let expected = "b463933d8e3f2792849867175e153746";
    let hinted = write_bytes("nds", &bytes);

    check_reference(hinted.path(), "0", expected);
    assert_eq!(generate_hash(hinted.path()).unwrap(), expected);

    let snes_hint = write_bytes("sfc", &bytes);
    check_reference(snes_hint.path(), "18", expected);

    assert_eq!(
        generate_hash_with_platform(snes_hint.path(), Platform::NintendoDs).unwrap(),
        expected
    );
}

#[test]
fn nds_filename_hints_do_not_apply_to_generic_extensions() {
    let expected = "5e03551ee336bcfc7f35be92c6405ffa";
    let bytes = selected_sections_rom();

    let hinted = write_bytes("NdS", &bytes);
    check_reference(hinted.path(), "0", expected);
    assert_eq!(generate_hash(hinted.path()).unwrap(), expected);

    for extension in ["bin", "rom"] {
        let generic = write_bytes(extension, &bytes);

        assert!(
            generate_hash(generic.path()).is_err(),
            ".{extension} must not select DS"
        );

        check_reference(generic.path(), "18", expected);

        assert_eq!(
            generate_hash_with_platform(generic.path(), Platform::NintendoDs).unwrap(),
            expected,
            "explicit DS selection must ignore .{extension}"
        );
    }
}
