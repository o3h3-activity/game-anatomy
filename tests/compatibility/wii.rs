use std::{path::Path, process::Command};

use game_anatomy::{
    ErrorKind, GameInfo, Platform, game_info, game_info_with_platform, generate_hash,
    generate_hash_with_platform,
};
use md5::{Digest, Md5};

use super::{check_reference, check_reference_rejects, gamecube::MAGIC as GAMECUBE_MAGIC, ps2};
use crate::common::{IsoFile, TempFixture, TempTree, file_md5, write_bytes, write_iso};

const MAGIC: &[u8; 4] = b"\x5d\x1c\x9e\xa3";

const GROUPS: usize = 0x40000;
const TABLE: usize = 0x40100;
const TABLE3: usize = 0x40200;
const REGION: usize = 0x4e000;
const MAIN: usize = 0x50000;
const MAIN_TMD: usize = MAIN + 0x300;
const DATA: usize = 0x60000;
const DOL: usize = 0x3000;
const CLUSTER: usize = 0x8000;
const PAYLOAD: usize = 0x7c00;

const WAD_TMD: usize = 0x100;
const WAD_CONTENT: usize = 0x340;
const CAP: usize = 64 * 1024 * 1024;

const STORED_MD5: &str = "9ca65b9c2d5a03de7e3bd303f78a5b0e";
const DECRYPTED_MD5: &str = "e815eb47c153d2d7e658b2aacc9dafd1";
const WAD_MD5: &str = "d4a3cc0ba8702897df7f6e6c294d7c51";

fn put32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_be_bytes());
}

fn word_field(bytes: &mut [u8], at: usize, value: usize) {
    put32(bytes, at, (value / 4).try_into().unwrap());
}

fn partition(bytes: &mut [u8], at: usize, tmd: &[u8; 4], data: usize, len: usize) {
    put32(bytes, at + 0x2a4, 4);
    word_field(bytes, at + 0x2a8, 0x300);
    word_field(bytes, at + 0x2b8, data);
    word_field(bytes, at + 0x2bc, len);
    bytes[at + 0x300..at + 0x304].copy_from_slice(tmd);
}

fn main_disc(len: usize, flag: u8, data_len: usize) -> Vec<u8> {
    let mut bytes = vec![0; len];

    bytes[..6].copy_from_slice(b"RWIE01");
    bytes[0x18..0x1c].copy_from_slice(MAGIC);
    bytes[0x61] = flag;
    put32(&mut bytes, REGION, 2);

    put32(&mut bytes, GROUPS, 1);
    word_field(&mut bytes, GROUPS + 4, TABLE);
    word_field(&mut bytes, TABLE, MAIN);

    partition(&mut bytes, MAIN, b"TMD0", DATA, data_len);

    bytes
}

fn stored_disc() -> Vec<u8> {
    let mut bytes = main_disc(0x80000, 0, 0x10004);

    put32(&mut bytes, GROUPS, 2);
    put32(&mut bytes, TABLE, u32::MAX);
    put32(&mut bytes, TABLE + 4, 1);
    word_field(&mut bytes, TABLE + 8, MAIN);

    put32(&mut bytes, GROUPS + 24, 1);
    word_field(&mut bytes, GROUPS + 28, TABLE3);
    word_field(&mut bytes, TABLE3, 0x52000);
    put32(&mut bytes, TABLE3 + 4, 3);
    partition(&mut bytes, 0x52000, b"TMD3", 0x78000, CLUSTER);

    bytes[DATA + 0x400..DATA + CLUSTER].fill(0x11);
    bytes[DATA + CLUSTER + 0x400..DATA + 2 * CLUSTER].fill(0x22);
    bytes[0x78400..0x80000].fill(0x33);

    bytes
}

fn decrypted_disc() -> Vec<u8> {
    let mut bytes = main_disc(DATA + 0x4300, 1, 0);
    put32(&mut bytes, DATA + 0x2454, 0xff);
    put32(&mut bytes, DATA + 0x2458, 0xff);
    word_field(&mut bytes, DATA + 0x420, DOL);

    for i in 0..18 {
        let address = 0x3100 + 0x100 * (17 - i);
        word_field(&mut bytes, DATA + DOL + i * 4, address);

        if i % 2 == 0 || i == 17 {
            word_field(&mut bytes, DATA + DOL + 0x90 + i * 4, 0xfc);
            bytes[DATA + address..DATA + address + 0xfc].fill((0x90 + 17 - i) as u8);
        }
    }

    bytes
}

fn wad() -> Vec<u8> {
    let mut bytes = vec![0; 0x3c0];
    bytes[4..8].copy_from_slice(b"Is\0\0");
    put32(&mut bytes, 8, 0x11);
    put32(&mut bytes, 0x10, 0x41);
    put32(&mut bytes, 0x14, 0x22c);

    bytes[WAD_TMD + 0x1df] = 2;
    put32(&mut bytes, WAD_TMD + 0x1f0, 17);
    put32(&mut bytes, WAD_TMD + 0x214, 1);
    bytes[WAD_CONTENT - 1] = 0xa5;

    for (index, byte) in bytes[WAD_CONTENT..0x360].iter_mut().enumerate() {
        *byte = index as u8;
    }

    for (index, byte) in bytes[0x380..0x390].iter_mut().enumerate() {
        *byte = 0xd0 + index as u8;
    }

    bytes
}

fn check_wii(path: &Path, expected: &str, serial: Option<&str>) {
    let info = GameInfo {
        platform: Some(Platform::Wii),
        serial: serial.map(str::to_owned),
        identity_md5: expected.into(),
        file_crc32: None,
        file_md5: None,
    };

    let auto = game_info(path).unwrap();
    assert_eq!(auto.retroachievements_platform_id(), 19);
    assert_eq!(auto, info);
    assert_eq!(game_info_with_platform(path, Platform::Wii).unwrap(), info);

    assert_eq!(generate_hash(path).unwrap(), expected);
    assert_eq!(
        generate_hash_with_platform(path, Platform::Wii).unwrap(),
        expected
    );
    check_reference(path, "19", expected);
}

#[test]
fn golden_disc_and_wad_hashes() {
    for (extension, bytes, expected, serial) in [
        ("iso", stored_disc(), STORED_MD5, Some("RWIE01")),
        ("iso", decrypted_disc(), DECRYPTED_MD5, Some("RWIE01")),
        ("wad", wad(), WAD_MD5, None),
    ] {
        let fixture = write_bytes(extension, &bytes);
        check_wii(fixture.path(), expected, serial);

        check_reference(fixture.path(), "0", expected);
    }
}

fn check_mutations(
    fixture: &TempFixture,
    original: &[u8],
    expected: &str,
    cases: &[(usize, bool)],
) {
    for &(at, included) in cases {
        fixture.overwrite(at as u64, &[original[at] ^ 0xff]);
        let actual = generate_hash_with_platform(fixture.path(), Platform::Wii).unwrap();
        assert_eq!(actual != expected, included, "mutation at {at:#x}");

        fixture.overwrite(at as u64, &original[at..at + 1]);
    }
}

#[test]
fn inclusion_and_padding() {
    let stored = stored_disc();
    check_mutations(
        &write_bytes("iso", &stored),
        &stored,
        STORED_MD5,
        &[
            (MAIN_TMD, true),
            (REGION + 3, true),
            (0x7ffff, true),
            (DATA + 0x3ff, false),
            (DATA + 2 * CLUSTER, false),
        ],
    );

    let decrypted = decrypted_disc();
    check_mutations(
        &write_bytes("iso", &decrypted),
        &decrypted,
        DECRYPTED_MD5,
        &[(DATA + 0x3100, true), (DATA + 0x4100, false)],
    );

    let wad = wad();
    check_mutations(
        &write_bytes("wad", &wad),
        &wad,
        WAD_MD5,
        &[
            (WAD_CONTENT - 1, true),
            (WAD_CONTENT + 31, true),
            (0x40, false),
            (0x80, false),
            (0x360, false),
            (0x390, false),
        ],
    );
}

fn disc_prefix(bytes: &[u8]) -> Md5 {
    let mut md5 = Md5::new();
    md5.update(&bytes[..0x80]);
    md5.update(&bytes[REGION..REGION + 4]);
    md5
}

#[test]
fn stored_disc_reads_cluster_data_from_an_absolute_file_offset() {
    const OFFSET: usize = 0x20000;
    let relative = MAIN + OFFSET;
    let mut bytes = main_disc(relative + CLUSTER, 0, CLUSTER);
    word_field(&mut bytes, MAIN + 0x2b8, OFFSET);

    // Both interpretations point to a full cluster, but only the first payload counts.
    bytes[OFFSET + 0x400..OFFSET + CLUSTER].fill(0xa1);
    bytes[relative + 0x400..relative + CLUSTER].fill(0xb2);

    let mut md5 = disc_prefix(&bytes);
    md5.update(b"TMD0");
    md5.update([0xa1; PAYLOAD]);
    let expected = hex::encode(md5.finalize());
    let fixture = write_bytes("iso", &bytes);
    check_wii(fixture.path(), &expected, Some("RWIE01"));
    check_reference(fixture.path(), "0", &expected);
}

#[test]
fn partition_groups_keep_order_and_duplicate_entries() {
    let mut bytes = stored_disc();
    bytes.copy_within(TABLE3..TABLE3 + 8, TABLE);
    bytes.copy_within(TABLE + 8..TABLE + 16, TABLE3);

    let mut md5 = disc_prefix(&bytes);
    md5.update(b"TMD3");
    md5.update([0x33; PAYLOAD]);

    for _ in 0..2 {
        md5.update(b"TMD0");
        md5.update([0x11; PAYLOAD]);
        md5.update([0x22; PAYLOAD]);
    }

    let fixture = write_bytes("iso", &bytes);
    check_capped(&fixture, md5);
}

#[test]
fn middle_groups_hash_in_order_even_without_a_complete_cluster() {
    let mut bytes = stored_disc();
    bytes[GROUPS..GROUPS + 32].fill(0);
    for (group, entry) in [(1, TABLE3), (2, TABLE + 8)] {
        put32(&mut bytes, GROUPS + group * 8, 1);
        word_field(&mut bytes, GROUPS + group * 8 + 4, entry);
    }
    word_field(&mut bytes, MAIN + 0x2bc, CLUSTER - 4);

    let mut md5 = disc_prefix(&bytes);
    md5.update(b"TMD3");
    md5.update([0x33; PAYLOAD]);
    md5.update(b"TMD0"); // fewer than 0x8000 bytes: TMD only
    let fixture = write_bytes("iso", &bytes);
    check_wii(fixture.path(), &hex::encode(md5.finalize()), Some("RWIE01"));
}

#[test]
fn update_only_disc_and_conflicting_signatures() {
    let mut bytes = stored_disc();
    put32(&mut bytes, GROUPS, 1);
    put32(&mut bytes, GROUPS + 24, 0);

    let disc = write_bytes("iso", &bytes[..REGION + 4]);
    let expected = "c258e643ea4715634b7bdcf75d88a7b9";
    check_wii(disc.path(), expected, Some("RWIE01"));

    bytes[4..8].copy_from_slice(b"Is\0\0");
    disc.overwrite(4, b"Is\0\0");
    check_capped(&disc, disc_prefix(&bytes));

    disc.overwrite(GROUPS as u64, &[0; 4]);
    assert_wii_error(disc.path(), ErrorKind::MissingContent);
    check_reference_rejects(disc.path(), "19");
}

fn zeroes(md5: &mut Md5, count: usize) {
    let zeros = [0; 64 * 1024];
    for _ in 0..count / zeros.len() {
        md5.update(&zeros[..]);
    }
    md5.update(&zeros[..count % zeros.len()]);
}

fn check_capped(fixture: &TempFixture, md5: Md5) {
    let expected = hex::encode(md5.finalize());
    assert_eq!(
        generate_hash_with_platform(fixture.path(), Platform::Wii).unwrap(),
        expected
    );
    check_reference(fixture.path(), "19", &expected);
}

#[test]
fn stored_disc_caps_tmd_and_clusters_independently() {
    let mut bytes = main_disc(MAIN_TMD + 4, 0, 1025 * CLUSTER);
    put32(&mut bytes, MAIN + 0x2a4, 0x7c01);

    let fixture = write_bytes("iso", &bytes);
    fixture.overwrite((MAIN_TMD + 0x7bff) as u64, &[0xa1, 0x55]);

    let omitted_cluster = DATA + 1024 * CLUSTER;
    fixture.overwrite((omitted_cluster - 1) as u64, &[0xa2]);
    fixture.overwrite((omitted_cluster + 0x400) as u64, &[0x66]);
    fixture.overwrite((omitted_cluster + CLUSTER - 1) as u64, &[0]);

    let mut md5 = disc_prefix(&bytes);
    md5.update(b"TMD0");
    zeroes(&mut md5, 0x7c00 - 5);
    md5.update([0xa1]);
    zeroes(&mut md5, 1024 * 0x7c00 - 1);
    md5.update([0xa2]);
    check_capped(&fixture, md5);
}

#[test]
fn decrypted_disc_caps_header_but_not_segments_and_narrows_partition_base() {
    const MIB: usize = 1024 * 1024;

    let mut bytes = main_disc(MAIN_TMD + 4, 2, 0);
    put32(&mut bytes, MAIN + 0x2b8, (DATA / 4) as u32 | 0x40000000);
    let fixture = write_bytes("iso", &bytes);

    let table_at = MIB + 0x40;
    let segment_at = MIB + 0x10000;

    let mut header = [0; 0x2460];
    put32(&mut header, 0x2454, MIB as u32);
    word_field(&mut header, 0x420, table_at);

    let mut table = [0; 0xd8];
    word_field(&mut table, 0, segment_at);
    word_field(&mut table, 0x90, MIB + 4);

    fixture.overwrite(DATA as u64, &header);
    fixture.overwrite((DATA + MIB - 1) as u64, &[0xa1, 0x55]);
    fixture.overwrite((DATA + table_at) as u64, &table);
    fixture.overwrite((DATA + segment_at + MIB) as u64, b"LAST");

    let mut md5 = disc_prefix(&bytes);
    md5.update(b"TMD0");
    md5.update(header);
    zeroes(&mut md5, MIB - header.len() - 1);
    md5.update([0xa1]);
    zeroes(&mut md5, MIB);
    md5.update(b"LAST");
    check_capped(&fixture, md5);
}

// Use a sparse fixture so the boundary costs only a few written blocks.
#[cfg(unix)]
#[test]
fn decrypted_partition_crossing_4gib_wraps_only_the_apploader_seek() {
    const BASE: u32 = 0xffff_e000;

    let mut disc = main_disc(MAIN_TMD + 4, 1, 0);
    put32(&mut disc, MAIN + 0x2b8, BASE / 4);
    put32(&mut disc, 0x454, 4); // low address of the apploader body length
    let fixture = write_bytes("iso", &disc);

    let mut header = [0; 0x2464];
    word_field(&mut header, 0x420, DOL);
    header[0x2460..].copy_from_slice(b"TAIL"); // excluded if the seek did not wrap
    fixture.overwrite(u64::from(BASE), &header);

    let mut table = [0; 0xd8];
    word_field(&mut table, 0, 0x3200);
    word_field(&mut table, 0x90, 4);
    fixture.overwrite(u64::from(BASE) + DOL as u64, &table);
    fixture.overwrite(u64::from(BASE) + 0x3200, b"CODE");

    let mut md5 = disc_prefix(&disc);
    md5.update(b"TMD0");
    md5.update(header);
    md5.update(b"CODE");
    check_wii(fixture.path(), &hex::encode(md5.finalize()), Some("RWIE01"));
}

#[test]
fn wad_reports_the_full_title_id_from_the_aligned_tmd_only() {
    let mut bytes = wad();
    bytes[WAD_TMD + 0x18c..WAD_TMD + 0x194].copy_from_slice(b"\0\x01\0\x01WAAE");

    let file = write_bytes("wad", &bytes);
    let digest = generate_hash(file.path()).unwrap();

    check_wii(file.path(), &digest, Some("0001000157414145"));

    // The final ID byte is now in alignment padding, outside the declared TMD.
    file.overwrite(0x14, &0x193_u32.to_be_bytes());

    assert_eq!(game_info(file.path()).unwrap().serial, None);
}

#[test]
fn wad_allows_zero_contents_and_empty_content() {
    let mut bytes = wad();
    bytes[WAD_TMD + 0x1df] = 0;
    let fixture = write_bytes("wad", &bytes[..WAD_CONTENT]);

    let mut md5 = Md5::new();
    md5.update(&bytes[WAD_TMD..WAD_CONTENT]);
    check_capped(&fixture, md5);

    bytes[WAD_TMD + 0x1df] = 2;
    put32(&mut bytes, WAD_TMD + 0x1f0, 0);
    let fixture = write_bytes("wad", &bytes[..WAD_CONTENT + 16]);

    let mut md5 = Md5::new();
    md5.update(&bytes[WAD_TMD..WAD_CONTENT + 16]);
    check_capped(&fixture, md5);
}

#[test]
fn wad_uses_both_content_count_bytes_and_keeps_aligned_sections_in_order() {
    const COUNT: u16 = 256;
    const TMD: usize = 0x40;

    let tmd_len = 0x1e4 + usize::from(COUNT) * 0x24;
    let content = TMD + tmd_len.next_multiple_of(64);
    let mut bytes = vec![0; content + usize::from(COUNT) * 64];

    bytes[4..8].copy_from_slice(b"Is\0\0");
    put32(&mut bytes, 0x14, tmd_len as u32);
    bytes[TMD + 0x1de..TMD + 0x1e0].copy_from_slice(&COUNT.to_be_bytes());

    for index in 0..COUNT {
        let i = usize::from(index);
        let record = TMD + 0x1e4 + i * 0x24;

        // Content indices descend; physical records, not indices, set hash order.
        bytes[record + 4..record + 6].copy_from_slice(&(COUNT - 1 - index).to_be_bytes());
        put32(&mut bytes, record + 12, if i % 2 == 0 { 64 } else { 16 });
        bytes[content + i * 64..content + (i + 1) * 64].fill(index as u8);
    }

    let mut md5 = Md5::new();
    md5.update(&bytes[TMD..content]);

    // Each pair holds 64 + 16 content bytes followed by 48 bytes of padding.
    for pair in bytes[content..].as_chunks::<128>().0 {
        md5.update(&pair[..80]);
    }

    let fixture = write_bytes("wad", &bytes);
    check_wii(fixture.path(), &hex::encode(md5.finalize()), None);
}

#[test]
fn wad_content_begins_after_capped_tmd() {
    let mut bytes = wad();
    put32(&mut bytes, 0x14, CAP as u32 + 1);
    bytes[WAD_TMD + 0x1df] = 1;
    put32(&mut bytes, WAD_TMD + 0x1f0, 1);
    let fixture = write_bytes("wad", &bytes[..WAD_CONTENT]);

    let content_at = WAD_TMD + CAP;
    fixture.overwrite(content_at as u64, &[0xab; 16]);
    fixture.overwrite((content_at + 64) as u64, &[0xcd; 16]);

    let mut md5 = Md5::new();
    md5.update(&bytes[WAD_TMD..WAD_CONTENT]);
    zeroes(&mut md5, CAP - (WAD_CONTENT - WAD_TMD));
    md5.update([0xab; 16]);
    check_capped(&fixture, md5);
}

#[test]
fn wad_content_cursor_uses_unclamped_low_word_or_capped_high_word() {
    for (high, low, next) in [(0, CAP as u32 + 17, CAP + 64), (1, 17, CAP)] {
        let mut bytes = wad();
        put32(&mut bytes, WAD_TMD + 0x1ec, high);
        put32(&mut bytes, WAD_TMD + 0x1f0, low);
        let fixture = write_bytes("wad", &bytes[..WAD_CONTENT]);

        let cap_end = WAD_CONTENT + CAP;
        fixture.overwrite((cap_end - 1) as u64, &[0xa1]);

        if high == 0 {
            fixture.overwrite(cap_end as u64, &[0x55; 16]);
            fixture.overwrite((cap_end + 32) as u64, &[0x66; 16]);
        }

        fixture.overwrite((WAD_CONTENT + next) as u64, &[0xa2; 16]);

        let mut md5 = Md5::new();
        md5.update(&bytes[WAD_TMD..WAD_CONTENT]);
        zeroes(&mut md5, CAP - 1);
        md5.update([0xa1]);
        md5.update([0xa2; 16]);
        check_capped(&fixture, md5);
    }
}

#[test]
fn wad_alignment_and_section_addresses_wrap_at_32_bits() {
    let mut bytes = vec![0; 0x290];
    bytes[4..8].copy_from_slice(b"Is\0\0");
    put32(&mut bytes, 8, 0xffff_ffc0);
    put32(&mut bytes, 0x10, 1);
    put32(&mut bytes, 0x14, 0x240);

    bytes[0x40 + 0x1df] = 2;
    put32(&mut bytes, 0x40 + 0x1f0, u32::MAX);
    put32(&mut bytes, 0x40 + 0x214, 1);
    bytes[0x280..].fill(0xab);
    let fixture = write_bytes("wad", &bytes);

    let mut md5 = Md5::new();
    md5.update(&bytes[0x40..]);
    check_capped(&fixture, md5);
}

fn assert_wii_error(path: &Path, kind: ErrorKind) {
    for result in [
        generate_hash(path),
        generate_hash_with_platform(path, Platform::Wii),
    ] {
        let error = result.unwrap_err();
        assert_eq!(error.kind(), kind, "{}: {error}", path.display());
    }
}

#[test]
fn wrong_signatures_are_unsupported() {
    for (extension, offset, magic) in [
        ("iso", 0x18, b"\x5d\x1c\x9e\x00"),
        ("iso", 0x1c, b"\xc2\x33\x9f\x3d"),
        ("wad", 4, b"Ib\0\0"),
    ] {
        let mut bytes = [0; 0x40];
        bytes[offset..offset + 4].copy_from_slice(magic);
        let fixture = write_bytes(extension, &bytes);
        let error = generate_hash_with_platform(fixture.path(), Platform::Wii).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnsupportedMedia);
        assert_eq!(error.to_string(), "not a supported Wii disc or WAD");
        check_reference_rejects(fixture.path(), "19");
    }

    let not_wad = write_bytes("wad", b"\0PBP\0\0\0\0");
    assert_wii_error(not_wad.path(), ErrorKind::UnsupportedMedia);
}

#[test]
fn disc_short_reads_fail_instead_of_returning_partial_hashes() {
    let bytes = stored_disc();

    for (end, label) in [
        (0x7f, "disc header"),
        (GROUPS + 31, "partition directory"),
        (REGION + 3, "region code"),
        (MAIN + 0x2ab, "partition TMD fields"),
        (MAIN_TMD + 3, "partition TMD"),
        (DATA + CLUSTER - 1, "cluster payload"),
    ] {
        let fixture = write_bytes("iso", &bytes[..end]);
        assert_wii_error(fixture.path(), ErrorKind::TruncatedContent);
        let error = generate_hash(fixture.path()).unwrap_err();
        assert!(error.to_string().contains(label), "{error}");
    }

    let fixture = write_bytes("iso", &bytes[..MAIN + 0x2bf]);
    fixture.overwrite((MAIN + 0x2a4) as u64, &[0; 4]);
    assert_wii_error(fixture.path(), ErrorKind::TruncatedContent);

    let fixture = write_bytes("iso", &bytes);
    fixture.overwrite(GROUPS as u64, &u32::MAX.to_be_bytes());
    assert_wii_error(fixture.path(), ErrorKind::TruncatedContent);

    let mut bytes = decrypted_disc();
    let fixture = write_bytes("iso", &bytes[..DATA + DOL + 0xd7]);
    assert_wii_error(fixture.path(), ErrorKind::TruncatedContent);

    word_field(&mut bytes, DATA + DOL + 17 * 4, 0x4300);
    bytes.resize(DATA + 0x4300 + 0xfb, 0x77);
    let fixture = write_bytes("iso", &bytes);
    assert_wii_error(fixture.path(), ErrorKind::TruncatedContent);
}

#[test]
fn wide_disc_word_addresses_do_not_alias_valid_offsets() {
    for (bytes, address_fields) in [
        (
            stored_disc(),
            &[GROUPS + 4, TABLE + 8, MAIN + 0x2a8, MAIN + 0x2b8][..],
        ),
        (
            decrypted_disc(),
            &[DATA + 0x420, DATA + DOL, DATA + DOL + 0x90][..],
        ),
    ] {
        let fixture = write_bytes("iso", &bytes);

        for &at in address_fields {
            fixture.overwrite(at as u64, &[bytes[at] | 0x40]);
            assert_wii_error(fixture.path(), ErrorKind::TruncatedContent);
            fixture.overwrite(at as u64, &bytes[at..at + 1]);
        }
    }

    let fixture = write_bytes("iso", &decrypted_disc());
    fixture.overwrite((DATA + 0x2454) as u64, &u32::MAX.to_be_bytes());
    assert_wii_error(fixture.path(), ErrorKind::MalformedMedia);
}

#[test]
fn wad_short_reads_fail_instead_of_returning_partial_hashes() {
    let header_only = write_bytes("wad", b"\0\0\0\0Is\0\0");
    assert_wii_error(header_only.path(), ErrorKind::TruncatedContent);

    let mut bytes = wad();
    let short_content = write_bytes("wad", &bytes[..0x38f]);
    assert_wii_error(short_content.path(), ErrorKind::TruncatedContent);

    put32(&mut bytes, 0x14, 0x1c0);

    for (end, label) in [
        (WAD_TMD + 0x1df, "content count"),
        (WAD_TMD + 0x1f3, "content length"),
    ] {
        let fixture = write_bytes("wad", &bytes[..end]);
        let error = generate_hash(fixture.path()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::TruncatedContent);
        assert!(error.to_string().contains(label), "{error}");
    }
}

#[test]
fn public_path_selection_and_playlist_precedence() {
    let tree = TempTree::new();
    check_wii(&tree.file("ware.WAD", &wad()), WAD_MD5, None);

    let disc = stored_disc();
    check_wii(&tree.file("first.bin", &disc), STORED_MD5, Some("RWIE01"));
    tree.file("second.bin", &decrypted_disc());

    for path in ["misleading.nes", "misleading.pbp"] {
        let path = tree.file(path, &disc);
        assert_eq!(
            generate_hash_with_platform(&path, Platform::Wii).unwrap(),
            STORED_MD5
        );
    }

    let nes = tree.root().join("misleading.nes");
    assert_eq!(
        game_info(&nes).unwrap().platform,
        Some(Platform::NintendoEntertainmentSystem)
    );

    let img = tree.file("fallback.img", &disc);
    let auto = game_info(&img).unwrap();
    assert_eq!(auto.identity_md5, file_md5(&img));
    assert_eq!(auto.platform, None);
    assert_eq!(
        generate_hash_with_platform(&img, Platform::Wii).unwrap(),
        STORED_MD5
    );

    let playlist = tree.file("discs.m3u", b"#EXTM3U\nfirst.bin\nsecond.bin\n");
    check_wii(&playlist, STORED_MD5, Some("RWIE01"));
}

#[test]
fn playstation_iso_evidence_takes_precedence_over_wii_magic() {
    let case = ps2::cases().into_iter().next().unwrap();
    let iso = write_iso(case.files);
    let expected = game_info(iso.path()).unwrap();
    assert_eq!(expected.identity_md5, case.expected);
    assert_eq!(expected.platform, Some(Platform::PlayStation2));

    iso.overwrite(0x18, MAGIC);
    assert_eq!(game_info(iso.path()).unwrap(), expected);
    assert_eq!(
        generate_hash_with_platform(iso.path(), Platform::Wii)
            .unwrap_err()
            .kind(),
        ErrorKind::TruncatedContent
    );

    iso.overwrite(0x1c, GAMECUBE_MAGIC);
    assert_eq!(game_info(iso.path()).unwrap(), expected);

    let mut files = ps2::cases().into_iter().next().unwrap().files;
    let mut exe = vec![0; 2048];
    exe[..8].copy_from_slice(b"PS-X EXE");
    files.push(IsoFile::new("PSX.EXE", exe));
    let ambiguous = write_iso(files);
    for (offset, magic) in [(0x18, MAGIC), (0x1c, GAMECUBE_MAGIC)] {
        ambiguous.overwrite(offset, magic);
        assert_eq!(
            generate_hash(ambiguous.path()).unwrap_err().kind(),
            ErrorKind::AmbiguousPlatform
        );
    }
}

#[test]
fn cli_prints_only_the_selected_digest() {
    let disc = write_bytes("iso", &stored_disc());

    for args in [&[][..], &["--platform", "wii"][..]] {
        let output = Command::new(env!("CARGO_BIN_EXE_game-anatomy"))
            .args(args)
            .arg(disc.path())
            .output()
            .unwrap();

        assert!(output.status.success(), "{:?}", output.stderr);
        assert_eq!(output.stdout, format!("{STORED_MD5}\n").as_bytes());
    }

    let invalid = write_bytes("wad", b"not a WAD");
    let output = Command::new(env!("CARGO_BIN_EXE_game-anatomy"))
        .arg(invalid.path())
        .output()
        .unwrap();

    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("not a supported Wii disc or WAD"));
}
