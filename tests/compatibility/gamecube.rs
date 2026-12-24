use std::{path::Path, process::Command};

use game_anatomy::{
    ErrorKind, GameInfo, Platform, game_info, game_info_with_platform, generate_hash,
    generate_hash_with_platform,
};
use md5::{Digest, Md5};

use super::{check_reference, check_reference_rejects};
use crate::common::{IsoFile, TempTree, file_md5, write_bytes, write_iso};

pub(super) const MAGIC: &[u8; 4] = b"\xc2\x33\x9f\x3d";
const PLATFORM: Platform = Platform::GameCube;
const DOL: usize = 0x3000;
const TABLE_LEN: usize = 0xd8;
const PREFIX_END: usize = 0x2465;
const SMALL_PAYLOAD: &[u8] = b"ABCxyzBCABC";

fn put32(image: &mut [u8], offset: usize, value: u32) {
    image[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
}

fn set_segment(image: &mut [u8], table: usize, slot: usize, offset: u32, size: u32) {
    put32(image, table + slot * 4, offset);
    put32(image, table + 0x90 + slot * 4, size);
}

// Derived from rcheevos test/hash/hash_data.c (fill_image, generate_gamecube_iso).
//
// MIT License
// Copyright (c) 2018 RetroAchievements.org
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.
fn upstream_disc() -> Vec<u8> {
    let size = 32u32 * 1024 * 1024;
    let mut remaining = size as usize;
    let mut image = vec![0; remaining];
    let mut seed = size ^ (size >> 8) ^ ((size - 1).wrapping_mul(25387));
    let mut pos = 0;

    while remaining != 0 {
        let byte = (seed >> 16) as u8;
        let (count, value) = match seed as u8 {
            0 => (
                (((seed >> 8) as usize & 0x3f) & !(remaining & 0xf)).max(1),
                0,
            ),
            1 => (((seed >> 8) as usize & 7) + 1, byte),
            n @ 2..=7 => (
                ((seed >> 8) as usize & 3) + 1,
                byte ^ [0xff, 0xa5, 0xc3, 0x96, 0x78, 0x78][usize::from(n - 2)],
            ),
            _ => (1, ((seed >> 8) ^ (seed >> 16)) as u8),
        };

        let written = count.min(remaining);
        image[pos..pos + written].fill(value);
        pos += written;
        remaining -= written;
        seed = seed.wrapping_mul(0x41c64e6d).wrapping_add(12345) & 0x7fff_ffff;
    }

    image[0x1c..0x20].copy_from_slice(MAGIC);
    put32(&mut image, 0x2454, 0xff);
    put32(&mut image, 0x2458, 0xff);
    put32(&mut image, 0x420, 0x3000);

    for slot in 0..18 {
        let offset = 0x3100 + 0x100 * slot as u32;
        let size = if slot % 2 == 0 { 0xff } else { 0 };
        set_segment(&mut image, 0x3000, slot, offset, size);
    }

    image
}

#[test]
fn upstream_gamecube_iso() {
    let tree = TempTree::new();
    let path = tree.file("test.iso", &upstream_disc());
    assert_eq!(path.metadata().unwrap().len(), 32 * 1024 * 1024);

    let expected = "c7803b704fa43d22d8f6e55f4789cb45";
    check_gamecube(&path, expected);
    check_reference(&path, "0", expected);
}

// Compare against explicit ID 16 even for names the C iterator doesn't map to GameCube.
fn check_gamecube(path: &Path, expected: &str) {
    assert_eq!(generate_hash(path).unwrap(), expected);
    check_forced_hash(path, expected);

    let metadata = GameInfo {
        platform: Some(PLATFORM),
        serial: None,
        identity_md5: expected.into(),
        file_crc32: None,
        file_md5: None,
    };
    for info in [game_info(path), game_info_with_platform(path, PLATFORM)] {
        let info = info.unwrap();
        assert_eq!(info, metadata);
        assert_eq!(info.retroachievements_platform_id(), 16);
    }
}

fn raw_disc(len: usize, dol: usize) -> Vec<u8> {
    let mut image = vec![0; len];
    image[0x1c..0x20].copy_from_slice(MAGIC);
    put32(&mut image, 0x420, dol as u32);
    image
}

fn small_disc() -> Vec<u8> {
    let mut image = raw_disc(0x320a, DOL);
    put32(&mut image, 0x2454, 3);
    put32(&mut image, 0x2458, 2);
    image[0x2460..PREFIX_END].copy_from_slice(b"LOAD!");

    set_segment(&mut image, DOL, 0, 0x3207, 3);
    set_segment(&mut image, DOL, 1, u32::MAX, 0);
    set_segment(&mut image, DOL, 6, 0x3101, 3);
    set_segment(&mut image, DOL, 7, 0x3208, 2);
    set_segment(&mut image, DOL, 17, 0x3207, 3);
    image[0x3207..0x320a].copy_from_slice(b"ABC");
    image[0x3101..0x3104].copy_from_slice(b"xyz");

    image
}

fn digest(parts: &[&[u8]]) -> String {
    let mut md5 = Md5::new();
    for part in parts {
        md5.update(part);
    }
    hex::encode(md5.finalize())
}

fn check_forced_hash(path: &Path, expected: &str) {
    assert_eq!(
        generate_hash_with_platform(path, PLATFORM).unwrap(),
        expected
    );
    check_reference(path, "16", expected);
}

#[test]
fn hashes_dol_slots_in_order_at_absolute_byte_offsets() {
    let mut image = small_disc();
    let fixture = write_bytes("iso", &image);
    check_forced_hash(
        fixture.path(),
        &digest(&[&image[..PREFIX_END], SMALL_PAYLOAD]),
    );

    image[DOL..DOL + TABLE_LEN].fill(0);
    let empty = write_bytes("iso", &image);
    check_forced_hash(empty.path(), &digest(&[&image[..PREFIX_END]]));
}

#[test]
fn all_18_dol_segments_contribute_in_table_order() {
    let mut image = raw_disc(0x3200, DOL);
    let payload = b"ABCDEFGHIJKLMNOPQR";

    for (slot, &byte) in payload.iter().enumerate() {
        // Permute physical order across both the code and data slots.
        let offset = 0x3100 + (slot * 7 % 18) * 4;
        image[offset] = byte;
        set_segment(&mut image, DOL, slot, offset as u32, 1);
    }

    let disc = write_bytes("iso", &image);
    check_forced_hash(disc.path(), &digest(&[&image[..0x2460], payload]));
}

#[test]
fn dol_offsets_inside_the_header_are_hashed_again() {
    let mut image = raw_disc(0x3104, DOL);
    image[0x100..0x104].copy_from_slice(b"ABCD");
    image[DOL + 0x100..].copy_from_slice(b"FAKE");
    set_segment(&mut image, DOL, 0, 0x100, 4);

    let disc = write_bytes("iso", &image);
    check_forced_hash(disc.path(), &digest(&[&image[..0x2460], b"ABCD"]));
}

#[test]
fn disc_id_region_number_and_revision_affect_identity() {
    let mut image = small_disc();
    image[..6].copy_from_slice(b"GABE01");
    let original = digest(&[&image[..PREFIX_END], SMALL_PAYLOAD]);

    for (offset, value) in [(1, b'X'), (3, b'J'), (6, 1), (7, 1)] {
        let saved = image[offset];
        image[offset] = value;
        let disc = write_bytes("iso", &image);
        let expected = digest(&[&image[..PREFIX_END], SMALL_PAYLOAD]);
        assert_ne!(expected, original);
        check_forced_hash(disc.path(), &expected);
        image[offset] = saved;
    }
}

#[test]
fn apploader_body_and_trailer_have_independent_boundaries() {
    let mut image = raw_disc(DOL + TABLE_LEN, DOL);
    image[0x2460..0x2468].copy_from_slice(b"LOADER!?");

    for (body, trailer, end) in [
        (0, 0, 0x2460),
        (3, 0, 0x2463),
        (0, 5, 0x2465),
        (2, 5, 0x2467),
    ] {
        put32(&mut image, 0x2454, body);
        put32(&mut image, 0x2458, trailer);
        let disc = write_bytes("iso", &image);
        check_forced_hash(disc.path(), &digest(&[&image[..end]]));
    }
}

#[cfg(unix)]
#[test]
fn sparse_dol_tables_and_segments_beyond_64_mib_use_unsigned_offsets() {
    for table_at in [0x0400_3000u32, 0x8000_3000] {
        let header = raw_disc(0x2460, table_at as usize);
        let disc = write_bytes("iso", &header);
        let mut table = [0; TABLE_LEN];
        let segment = table_at + 0x101;
        set_segment(&mut table, 0, 17, segment, 4);
        disc.overwrite(u64::from(table_at), &table);
        disc.overwrite(u64::from(segment), b"CODE");

        check_gamecube(disc.path(), &digest(&[&header, b"CODE"]));
    }
}

#[test]
fn relocated_dol_table_selects_the_same_absolute_payloads() {
    const MOVED: usize = 0x2801;
    let mut image = small_disc();
    image.copy_within(DOL..DOL + TABLE_LEN, MOVED);
    image[DOL..DOL + TABLE_LEN].fill(0);
    put32(&mut image, 0x420, MOVED as u32);

    let disc = write_bytes("iso", &image);
    check_forced_hash(disc.path(), &digest(&[&image[..PREFIX_END], SMALL_PAYLOAD]));
}

#[test]
fn only_the_apploader_prefix_and_dol_payloads_affect_identity() {
    let mut image = small_disc();
    put32(&mut image, 0x424, 0x2a00); // filesystem table
    put32(&mut image, 0x428, 0x100);
    let fixture = write_bytes("iso", &image);
    let expected = digest(&[&image[..PREFIX_END], SMALL_PAYLOAD]);

    fixture.overwrite((PREFIX_END - 1) as u64, b"?");
    let changed = digest(&[&image[..PREFIX_END - 1], b"?", SMALL_PAYLOAD]);
    assert_ne!(changed, expected);
    check_forced_hash(fixture.path(), &changed);
    fixture.overwrite((PREFIX_END - 1) as u64, b"!");

    fixture.overwrite(0x3209, b"!");
    let changed = digest(&[&image[..PREFIX_END], b"AB!xyzB!AB!"]);
    assert_ne!(changed, expected);
    check_forced_hash(fixture.path(), &changed);
    fixture.overwrite(0x3209, b"C");

    // Padding, filesystem, DOL load addresses, BSS, entry point and unrelated data.
    for offset in [
        PREFIX_END,
        0x2a00,
        DOL + 0x48,
        DOL + 0xd8,
        DOL + 0xdc,
        DOL + 0xe0,
        0x31ff,
    ] {
        fixture.overwrite(offset as u64, b"!");
        check_forced_hash(fixture.path(), &expected);
        fixture.overwrite(offset as u64, &image[offset..offset + 1]);
    }

    fixture.overwrite(image.len() as u64, b"trailing bytes");
    check_forced_hash(fixture.path(), &expected);
}

#[test]
fn caps_the_prefix_but_streams_the_entire_segment_through_eof() {
    const CAP: usize = 0x100000;
    const TABLE: usize = 0x100040;
    const SEGMENT: usize = 0x110001;
    const LEN: usize = 0x100001;
    let mut image = raw_disc(SEGMENT + LEN, TABLE);
    put32(&mut image, 0x2454, CAP as u32);
    set_segment(&mut image, TABLE, 0, SEGMENT as u32, LEN as u32);
    image[CAP - 1..CAP + 1].copy_from_slice(b"AB");
    image[SEGMENT] = b'C';
    image[SEGMENT + LEN - 1] = b'D';

    let fixture = write_bytes("iso", &image);
    check_forced_hash(fixture.path(), &digest(&[&image[..CAP], &image[SEGMENT..]]));
}

#[test]
fn apploader_cap_includes_exactly_the_first_mib() {
    const CAP: usize = 0x100000;
    const TABLE: usize = CAP + 0x40;
    let mut image = raw_disc(TABLE + TABLE_LEN, TABLE);
    image[CAP - 2..CAP + 1].copy_from_slice(b"ABC");
    put32(&mut image, 0x2454, (CAP - 0x2460 - 1) as u32);

    for (trailer, end) in [(0, CAP - 1), (1, CAP), (2, CAP)] {
        put32(&mut image, 0x2458, trailer);
        let disc = write_bytes("iso", &image);
        check_forced_hash(disc.path(), &digest(&[&image[..end]]));
    }
}

#[test]
fn segment_streaming_preserves_bytes_across_chunk_boundaries() {
    const START: usize = 0x3101;
    let mut image = raw_disc(START + 0x100002, DOL);
    for boundary in [0x10000, 0x100000] {
        image[START + boundary - 2..START + boundary + 2].copy_from_slice(b"ABCD");
        for length in [boundary - 1, boundary, boundary + 1] {
            set_segment(&mut image, DOL, 0, START as u32, length as u32);
            let disc = write_bytes("iso", &image);
            let expected = digest(&[&image[..0x2460], &image[START..START + length]]);
            check_forced_hash(disc.path(), &expected);
        }
    }
}

#[test]
fn dol_table_may_end_exactly_at_eof() {
    let mut image = raw_disc(DOL + TABLE_LEN, DOL);
    image[DOL - 4..DOL].copy_from_slice(b"LAST");
    set_segment(&mut image, DOL, 17, (DOL - 4) as u32, 4);
    let disc = write_bytes("iso", &image);
    check_forced_hash(disc.path(), &digest(&[&image[..0x2460], b"LAST"]));

    let short = write_bytes("iso", &image[..image.len() - 1]);
    assert_parse_error(short.path(), ErrorKind::TruncatedContent);
}

fn assert_forced_error(path: &Path, kind: ErrorKind) {
    let hash_error = generate_hash_with_platform(path, PLATFORM).unwrap_err();
    let info_error = game_info_with_platform(path, PLATFORM).unwrap_err();
    for error in [hash_error, info_error] {
        assert_eq!(error.kind(), kind, "{}: {error}", path.display());
    }
}

fn assert_parse_error(path: &Path, kind: ErrorKind) {
    assert_forced_error(path, kind);
    for error in [
        generate_hash(path).unwrap_err(),
        game_info(path).unwrap_err(),
    ] {
        assert_eq!(error.kind(), kind, "{}: {error}", path.display());
    }
}

#[test]
fn forced_selection_requires_a_complete_gamecube_signature() {
    let tree = TempTree::new();
    let absent = [0; 0x20];
    let mut partial = [0; 0x1f];
    partial[0x1c..].copy_from_slice(&MAGIC[..3]);
    let mut wrong = absent;
    wrong[0x1c..].copy_from_slice(MAGIC);
    wrong[0x1f] ^= 1;
    let mut wii = absent;
    wii[0x18..0x1c].copy_from_slice(b"\x5d\x1c\x9e\xa3");

    for (path, bytes) in [
        ("absent.iso", &absent[..]),
        ("wrong.iso", &wrong[..]),
        ("wii.iso", &wii[..]),
    ] {
        let disc = tree.file(path, bytes);
        assert_forced_error(&disc, ErrorKind::UnsupportedMedia);
        check_reference_rejects(&disc, "16");
    }
    let missing = tree.root().join("missing.iso");
    assert_forced_error(&missing, ErrorKind::Io);
    check_reference_rejects(&missing, "16");

    // The C reader doesn't check short reads; compare only complete signatures.
    assert_forced_error(
        &tree.file("partial.iso", &partial),
        ErrorKind::UnsupportedMedia,
    );
}

#[test]
fn truncated_and_overflowing_ranges_never_produce_a_digest() {
    let tree = TempTree::new();
    let mut image = small_disc();
    for (path, end) in [
        ("apploader-lengths.iso", 0x245b),
        ("prefix.iso", PREFIX_END - 1),
        ("segment.iso", image.len() - 1),
    ] {
        assert_parse_error(&tree.file(path, &image[..end]), ErrorKind::TruncatedContent);
    }

    set_segment(&mut image, DOL, 0, 0xffff_fff0, 0x40);
    let far_segment = tree.file("far-segment.iso", &image);
    assert_parse_error(&far_segment, ErrorKind::TruncatedContent);
    set_segment(&mut image, DOL, 0, 0x3207, 3);

    set_segment(&mut image, DOL, 17, 0x3209, 2);
    let last = tree.file("last-segment.iso", &image);
    assert_parse_error(&last, ErrorKind::TruncatedContent);
    set_segment(&mut image, DOL, 17, 0x3207, 3);

    put32(&mut image, 0x420, 0xffff_fff0);
    let far_table = tree.file("far-table.iso", &image);
    assert_parse_error(&far_table, ErrorKind::TruncatedContent);
    put32(&mut image, 0x420, DOL as u32);

    for (body, trailer) in [(u32::MAX, 0), (0x7fff_ffff, 0x7fff_ffff)] {
        put32(&mut image, 0x2454, body);
        put32(&mut image, 0x2458, trailer);
        let overflowing = tree.file("overflowing-apploader.iso", &image);
        assert_parse_error(&overflowing, ErrorKind::MalformedMedia);
    }
}

#[test]
fn selection_respects_hints_img_fallback_and_playlist_order() {
    let tree = TempTree::new();
    let mut image = small_disc();
    let expected = digest(&[&image[..PREFIX_END], SMALL_PAYLOAD]);

    for path in ["images/first.ISO", "raw.gcm", "raw.GcM", "raw.bin", "raw"] {
        check_gamecube(&tree.file(path, &image), &expected);
    }
    check_reference(&tree.root().join("images/first.ISO"), "0", &expected);

    let img = tree.file("fallback.img", &image);
    let info = game_info(&img).unwrap();
    assert_eq!(info.platform, None);
    assert_eq!(info.identity_md5, file_md5(&img));
    check_forced_hash(&img, &expected);

    let nes = tree.file("misleading.nes", &image);
    assert_eq!(
        game_info(&nes).unwrap().platform,
        Some(Platform::NintendoEntertainmentSystem)
    );
    check_forced_hash(&nes, &expected);
    check_forced_hash(&tree.file("misleading.pbp", &image), &expected);

    image[PREFIX_END - 1] = b'?';
    let second = tree.file("images/second.iso", &image);
    assert_ne!(generate_hash(&second).unwrap(), expected);
    let playlist = tree.file(
        "discs.m3u",
        b"#EXTM3U\nimages/first.ISO\nimages/second.iso\n",
    );
    check_gamecube(&playlist, &expected);
    check_reference(&playlist, "0", &expected);

    image[..4].copy_from_slice(b"\0PBP");
    let pbp = tree.file("pbp-magic.pbp", &image);
    check_forced_hash(&pbp, &digest(&[&image[..PREFIX_END], SMALL_PAYLOAD]));
}

#[test]
fn nested_playlists_resolve_gcm_relative_to_each_playlist() {
    let tree = TempTree::new();
    let image = small_disc();
    tree.file("lists/discs/first.GcM", &image);
    tree.file("lists/inner.M3U", b"#EXTM3U\r\ndiscs/first.GcM \t\r\n");
    let outer = tree.file("outer.m3u", b"lists/inner.M3U\nmissing.iso\n");
    check_gamecube(&outer, &digest(&[&image[..PREFIX_END], SMALL_PAYLOAD]));
}

#[test]
fn missing_first_disc_does_not_fall_through_to_a_valid_gamecube_disc() {
    let tree = TempTree::new();
    tree.file("second.iso", &small_disc());
    let playlist = tree.file("discs.m3u", b"missing.iso\nsecond.iso\n");
    assert_parse_error(&playlist, ErrorKind::Io);
    check_reference_rejects(&playlist, "16");
    check_reference_rejects(&playlist, "0");
}

#[test]
fn explicit_gamecube_never_falls_back_to_a_generic_img_hash() {
    for (bytes, kind) in [
        (vec![0; 0x20], ErrorKind::UnsupportedMedia),
        (raw_disc(0x2460, DOL), ErrorKind::TruncatedContent),
    ] {
        let img = write_bytes("img", &bytes);
        assert_eq!(generate_hash(img.path()).unwrap(), digest(&[&bytes]));
        assert_forced_error(img.path(), kind);
    }
}

#[test]
fn incomplete_playstation_filesystem_does_not_mask_gamecube_content() {
    let iso = write_iso(vec![
        IsoFile::new("SYSTEM.CNF", b"BOOT2 = cdrom0:\\MISSING.ELF;1\n".to_vec()),
        IsoFile::new("PSP_GAME/PARAM.SFO", vec![0; 32]),
    ]);
    let image = small_disc();
    iso.overwrite(0, &image);
    let expected = digest(&[&image[..PREFIX_END], SMALL_PAYLOAD]);
    check_gamecube(iso.path(), &expected);
    check_reference(iso.path(), "0", &expected);
}

#[test]
fn gamecube_precedes_wad_magic_unless_wii_is_selected() {
    let mut image = small_disc();
    image[4..8].copy_from_slice(b"Is\0\0");
    put32(&mut image, 0x14, 0x200);
    let disc = write_bytes("iso", &image);
    let expected = digest(&[&image[..PREFIX_END], SMALL_PAYLOAD]);
    check_gamecube(disc.path(), &expected);
    check_reference(disc.path(), "0", &expected);

    let wad = digest(&[&image[0x40..0x240]]);
    let info = game_info_with_platform(disc.path(), Platform::Wii).unwrap();
    assert_eq!(info.platform, Some(Platform::Wii));
    assert_eq!(info.identity_md5, wad);
    check_reference(disc.path(), "19", &wad);
}

#[test]
fn dual_signatures_prefer_gamecube_unless_wii_is_selected() {
    const REGION: usize = 0x4e000;
    let mut image = raw_disc(REGION + 4, DOL);
    image[0x18..0x1c].copy_from_slice(b"\x5d\x1c\x9e\xa3");
    put32(&mut image, 0x40000, 1);
    put32(&mut image, 0x40004, 0x40100 / 4);
    put32(&mut image, 0x40104, 1);
    image[REGION..].copy_from_slice(b"AREA");

    let fixture = write_bytes("iso", &image);
    let path = fixture.path();
    let gamecube = digest(&[&image[..0x2460]]);
    let wii = digest(&[&image[..0x80], b"AREA"]);
    let auto = game_info(path).unwrap();
    assert_eq!(auto.platform, Some(PLATFORM));
    assert_eq!(auto.identity_md5, gamecube);
    check_reference(path, "0", &gamecube);
    check_forced_hash(path, &gamecube);

    let forced_wii = game_info_with_platform(path, Platform::Wii).unwrap();
    assert_eq!(forced_wii.platform, Some(Platform::Wii));
    assert_eq!(forced_wii.identity_md5, wii);
    check_reference(path, "19", &wii);
}

#[test]
fn cli_prints_only_the_selected_digest() {
    let tree = TempTree::new();
    let image = small_disc();
    let disc = tree.file("disc.iso", &image);
    let playlist = tree.file("disc.m3u", b"disc.iso\n");
    let expected = digest(&[&image[..PREFIX_END], SMALL_PAYLOAD]);
    let stdout = format!("{expected}\n");

    for path in [disc, playlist] {
        for args in [&[][..], &["--platform", "gamecube"][..]] {
            let output = Command::new(env!("CARGO_BIN_EXE_game-anatomy"))
                .args(args)
                .arg(&path)
                .output()
                .unwrap();

            assert!(output.status.success(), "{:?}", output.stderr);
            assert_eq!(output.stdout, stdout.as_bytes());
        }
    }

    let invalid = write_bytes("iso", b"not a disc");
    let output = Command::new(env!("CARGO_BIN_EXE_game-anatomy"))
        .args(["--platform", "gamecube"])
        .arg(invalid.path())
        .output()
        .unwrap();

    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("not a GameCube disc"));
}
