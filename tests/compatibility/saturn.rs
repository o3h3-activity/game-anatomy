use std::path::{Path, PathBuf};
use std::process::Command;

use game_anatomy::{
    ErrorKind, GameInfo, Platform, game_info, game_info_with_platform, generate_hash,
    generate_hash_with_platform,
};
use md5::{Digest, Md5};

use super::{check_reference, check_reference_rejects, msf, raw_sectors, upstream};
use crate::common::{IsoFile, TempTree, file_md5, write_iso};

const SATURN: Platform = Platform::SegaSaturn;
const UPSTREAM_MD5: &str = "4cd9c8e41cd8d137be15bbe6a93ae1d8";

fn header() -> Vec<u8> {
    let mut image = upstream::generic_file(512);
    image[..16].copy_from_slice(b"SEGA SEGASATURN ");
    image
}

fn cue(tree: &TempTree, image: &[u8]) -> PathBuf {
    tree.file("game.bin", image);
    tree.file(
        "game.cue",
        b"FILE \"game.bin\" BINARY\n  TRACK 01 MODE1/2048\n    INDEX 01 00:00:00\n",
    )
}

fn track_cue(tree: &TempTree, mode: &str, indices: &str, data: &[u8]) -> PathBuf {
    tree.file("track.bin", data);
    tree.file(
        "track.cue",
        format!("FILE \"track.bin\" BINARY\nTRACK 01 {mode}\n{indices}\n").as_bytes(),
    )
}

fn check_explicit(path: &Path, expected: &str) -> GameInfo {
    check_reference(path, "39", expected);
    let info = game_info_with_platform(path, SATURN).unwrap();
    assert_eq!(info.platform, Some(SATURN));
    assert_eq!(info.platform_slug(), "saturn");
    assert_eq!(info.retroachievements_platform_id(), 39);
    assert_eq!(info.identity_md5, expected);
    assert_eq!(info.serial, None);
    assert_eq!(info.file_crc32, None);
    assert_eq!(info.file_md5, None);
    assert_eq!(generate_hash_with_platform(path, SATURN).unwrap(), expected);
    info
}

fn check_disc(path: &Path, expected: &str) {
    let info = check_explicit(path, expected);
    check_reference(path, "0", expected);
    assert_eq!(game_info(path).unwrap(), info);
    assert_eq!(generate_hash(path).unwrap(), expected);
}

fn reject_disc(path: &Path) {
    check_reference_rejects(path, "39");
    check_reference_rejects(path, "0");
    assert!(generate_hash(path).is_err());
    assert!(game_info(path).is_err());
    assert_eq!(
        generate_hash_with_platform(path, SATURN)
            .unwrap_err()
            .kind(),
        ErrorKind::UnsupportedMedia
    );
    assert_eq!(
        game_info_with_platform(path, SATURN).unwrap_err().kind(),
        ErrorKind::UnsupportedMedia
    );
}

// rcheevos test/hash/test_rc_hash_disc.c (license in upstream.rs). Use a real
// CUE instead of the mock reader's filename string, with the same 512-byte BIN.
#[test]
fn test_hash_saturn() {
    let tree = TempTree::new();
    check_disc(&cue(&tree, &header()), UPSTREAM_MD5);
}

#[test]
fn saturn_product_number_ignores_padding_version_and_sega_cd_headers() {
    let tree = TempTree::new();
    let mut disc = header();
    disc[0x20..0x30].copy_from_slice(b"T-99901G  V1.000");

    let sheet = cue(&tree, &disc);
    let info = game_info(&sheet).unwrap();

    assert_eq!(info.serial.as_deref(), Some("T-99901G"));
    assert_eq!(info.identity_md5, generate_hash(&sheet).unwrap());

    disc[..16].copy_from_slice(b"SEGADISCSYSTEM  ");
    let sheet = cue(&tree, &disc);
    let sega_cd = game_info_with_platform(&sheet, SATURN).unwrap();

    assert_eq!(sega_cd.serial, None);
}

#[test]
fn test_hash_saturn_invalid_header() {
    let tree = TempTree::new();
    reject_disc(&cue(&tree, &upstream::generic_file(512)));
}

#[test]
fn only_the_first_512_payload_bytes_identify_the_disc() {
    let tree = TempTree::new();
    let mut disc = header();
    disc.resize(4096, 0x55);
    for offset in [512, 2047, 2048, 4095] {
        disc[offset] ^= 0xff;
        check_disc(&tree.file("game.ISO", &disc), UPSTREAM_MD5);
    }
    for offset in [16, 255, 256, 511] {
        disc[offset] ^= 0xff;
        let expected = hex::encode(Md5::digest(&disc[..512]));
        check_disc(&tree.file("game.ISO", &disc), &expected);
    }
}

#[test]
fn signature_is_exact_case_sensitive_and_at_sector_zero() {
    let tree = TempTree::new();
    let mut disc = [0; 4096];
    for marker in [
        b"sega segasaturn ",
        b"SEGA SEGASATURN\0",
        b"SEGA SEGAKATANA ",
    ] {
        disc[..16].copy_from_slice(marker);
        reject_disc(&cue(&tree, &disc));
    }
    disc.fill(0);
    for offset in [1, 2048] {
        disc[offset..offset + 512].copy_from_slice(&header());
        reject_disc(&cue(&tree, &disc));
    }
}

#[test]
fn every_signature_byte_is_required_for_both_sega_markers() {
    let tree = TempTree::new();
    let mut image = header();
    for marker in [b"SEGA SEGASATURN ", b"SEGADISCSYSTEM  "] {
        image[..16].copy_from_slice(marker);
        for i in 0..16 {
            image[i] ^= 1;
            reject_disc(&cue(&tree, &image));
            image[i] ^= 1;
        }
    }
}

#[test]
fn explicit_shared_algorithm_accepts_sega_cd_without_misidentifying_it() {
    // test_hash_sega_cd uses the very same C algorithm as console 39.
    let tree = TempTree::new();
    let mut image = header();
    image[..16].copy_from_slice(b"SEGADISCSYSTEM  ");
    let expected = "574498e1453cb8934df60c4ab906e783";
    let sheet = cue(&tree, &image);
    image.resize(2048, 0);
    for path in [sheet, tree.file("game.iso", &image)] {
        check_explicit(&path, expected);
        check_reference(&path, "0", expected);
        assert!(game_info(&path).is_err());
        assert!(generate_hash(&path).is_err());
    }
}

#[test]
fn raw_bin_and_mixed_mode_cue_skip_sector_framing_and_audio() {
    let tree = TempTree::new();
    let iso = write_iso(vec![]);
    iso.overwrite(0, &header());
    check_disc(iso.path(), UPSTREAM_MD5);
    let cooked = std::fs::read(iso.path()).unwrap();
    for mode in [1, 2] {
        let mut raw = raw_sectors(&cooked, mode);
        let bin = tree.file("Track 01.bin", &raw);
        // Small .bins get a generic file hash from the C iterator. Compare
        // their platform-aware detection with the explicit C disc reader.
        let expected = check_explicit(&bin, UPSTREAM_MD5);
        assert_eq!(game_info(&bin).unwrap(), expected);
        let sheet = tree.file(
            "disc.CuE",
            format!(
                 "FILE \"Track 01.bin\" BINARY\n  TRACK 01 MODE{mode}/2352\n    PREGAP 00:02:00\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    INDEX 01 {}\n",
                 msf(raw.len() / 2352)
            )
            .as_bytes(),
        );
        raw.extend_from_slice(&[0xa5; 2352]);
        tree.file("Track 01.bin", &raw);
        check_disc(&sheet, UPSTREAM_MD5);

        // The C iterator probes .bin files as discs only above 32 MiB.
        std::fs::OpenOptions::new()
            .write(true)
            .open(&bin)
            .unwrap()
            .set_len(15_000 * 2352)
            .unwrap();
        check_disc(&bin, UPSTREAM_MD5);
    }
}

#[test]
fn cue_mode2_2336_skips_only_the_xa_subheader() {
    let tree = TempTree::new();
    let mut sector = [0x33; 2336];
    sector[8..520].copy_from_slice(&header());
    tree.file("disc.bin", &sector);
    let sheet = tree.file(
        "disc.cue",
        b"FILE \"disc.bin\" BINARY\nTRACK 01 MODE2/2336\nINDEX 01 00:00:00\n",
    );
    check_disc(&sheet, UPSTREAM_MD5);
}

// Adapt the sector-size vectors from test_rc_cdreader.c. Unlike its layout-only
// assertions, provide valid BCD addresses so the C reader can read LBA zero.
#[test]
fn sector_sixteen_overrides_conflicting_cue_modes_even_after_a_stored_pregap() {
    let tree = TempTree::new();
    for (pregap, indices) in [
        (0, "INDEX 01 00:00:00"),
        (150, "INDEX 00 00:00:00\nINDEX 01 00:02:00"),
    ] {
        for (stride, offset, declared) in [
            (2352, 16, "MODE2/2352"),
            (2352, 24, "MODE1/2352"),
            (2352, 16, "MODE1/2048"),
            (2336, 16, "MODE2/2352"),
            (2336, 24, "MODE2/2336"),
            (2048, 0, "MODE2/2352"),
        ] {
            // Stock C requires the initial 2352-stride probe to fit before
            // trying smaller strides. Use upstream's 200-sector pregap image.
            let sectors = if pregap == 0 { 32 } else { 200 };
            let mut disc = vec![0; sectors * stride];
            disc[offset..offset + 512].copy_from_slice(&header());
            let toc = &mut disc[(pregap + 16) * stride..];
            if offset != 0 {
                toc[1..11].fill(0xff);
                toc[13] = if pregap == 0 { 2 } else { 4 };
                toc[14] = 0x16;
                toc[15] = 2;
            }
            // No descriptor at all for the sync-only cases: even a mode-2
            // byte doesn't make rcheevos skip an XA subheader without CD001.
            if offset != 16 {
                toc[offset + 1..offset + 6].copy_from_slice(b"CD001");
            }
            check_disc(&track_cue(&tree, declared, indices, &disc), UPSTREAM_MD5);
            if pregap == 0 {
                check_disc(&tree.file("direct.iso", &disc), UPSTREAM_MD5);
            } else if stride == 2048 {
                // A shorter image still contains CD001 but cannot complete
                // the initial probe, so the declared raw mode wins.
                disc.truncate((pregap + 32) * stride);
                reject_disc(&track_cue(&tree, declared, indices, &disc));
            }
        }
    }

    // Without sync or CD001, a CUE's declaration wins over file length.
    let mut disc = vec![0; 32 * 2048];
    disc[24..536].copy_from_slice(&header());
    check_disc(
        &track_cue(&tree, "MODE2/2352", "INDEX 01 00:00:00", &disc),
        UPSTREAM_MD5,
    );
}

#[test]
fn direct_layout_fallback_prefers_2352_then_2048_then_2336() {
    let tree = TempTree::new();
    for (size, offset) in [(2352 * 128, 24), (2336 * 64, 0), (2336, 8)] {
        let mut disc = vec![0; size];
        disc[offset..offset + 512].copy_from_slice(&header());
        check_disc(&tree.file("disc.iso", &disc), UPSTREAM_MD5);
    }
}

#[test]
fn a_short_mode_one_bin_can_be_identified_from_its_physical_sync_header() {
    let tree = TempTree::new();
    let mut cooked = header();
    cooked.resize(2048, 0);
    let raw = raw_sectors(&cooked, 1);
    let path = tree.file("short.bin", &raw);
    // Without sector 16 or a CUE, stock C guesses a 24-byte header by
    // length. Keep our additional support for unambiguous MODE1 sync.
    check_reference_rejects(&path, "39");
    let expected = check_explicit(
        &track_cue(&tree, "MODE1/2352", "INDEX 01 00:00:00", &raw),
        UPSTREAM_MD5,
    );
    assert_eq!(game_info(&path).unwrap(), expected);
    assert_eq!(game_info_with_platform(&path, SATURN).unwrap(), expected);
}

#[test]
fn later_audio_cannot_supply_a_layout_probe_for_a_short_first_track() {
    let tree = TempTree::new();
    let mut disc = header();
    disc.resize(2048 + 20 * 2352, 0);
    disc[16 * 2352 + 1..16 * 2352 + 11].fill(0xff);
    let sheet = track_cue(
        &tree,
        "MODE1/2048",
        "INDEX 01 00:00:00\nTRACK 02 AUDIO\nINDEX 01 00:00:01",
        &disc,
    );
    // The C reader doesn't enforce the end of track 1 during its probe.
    assert_eq!(generate_hash(&sheet).unwrap(), UPSTREAM_MD5);
    assert_eq!(
        generate_hash_with_platform(&sheet, SATURN).unwrap(),
        UPSTREAM_MD5
    );
}

#[test]
fn header_can_survive_a_corrupt_filesystem_and_partial_final_sector() {
    let tree = TempTree::new();
    let mut disc = header();
    // Only the CUE provides a sector layout for a bare 512-byte header.
    check_disc(&cue(&tree, &disc), UPSTREAM_MD5);
    reject_disc(&tree.file("disc.iso", &disc));
    disc.resize(24 * 2048 + 37, 0);
    disc[16 * 2048..16 * 2048 + 7].copy_from_slice(b"\x01CD001\x01");
    check_disc(&tree.file("disc.iso", &disc), UPSTREAM_MD5);
    check_disc(&cue(&tree, &disc), UPSTREAM_MD5);
}

#[test]
fn short_raw_headers_must_supply_all_512_bytes_after_framing() {
    let tree = TempTree::new();
    for (mode, offset) in [("MODE2/2336", 8), ("MODE1/2352", 16), ("MODE2/2352", 24)] {
        let mut disc = vec![0; offset];
        disc.extend_from_slice(&header());
        let sheet = track_cue(&tree, mode, "INDEX 01 00:00:00", &disc);
        check_disc(&sheet, UPSTREAM_MD5);
        // C ignores the read count. Never compare a short read to its stack bytes.
        disc.pop();
        tree.file("track.bin", &disc);
        assert_eq!(
            game_info(&sheet).unwrap_err().kind(),
            ErrorKind::TruncatedContent
        );
        assert_eq!(
            game_info_with_platform(&sheet, SATURN).unwrap_err().kind(),
            ErrorKind::TruncatedContent
        );
    }
}

#[test]
fn subchannel_sectors_are_supported_beyond_the_stock_c_reader() {
    let tree = TempTree::new();
    for (mode, offset) in [(1, 16), (2, 24)] {
        let mut disc = vec![0; 2448 * 24];
        for sector in disc.as_chunks_mut::<2448>().0 {
            sector[1..11].fill(0xff);
            sector[15] = mode;
            sector[2352..].fill(0xa5);
        }
        disc[offset..offset + 512].copy_from_slice(&header());
        let sheet = track_cue(
            &tree,
            &format!("MODE{mode}/2448"),
            "INDEX 01 00:00:00",
            &disc,
        );
        for path in [sheet, tree.file("game.mdf", &disc)] {
            let info = game_info(&path).unwrap();
            assert_eq!(info.platform, Some(SATURN));
            assert_eq!(info.identity_md5, UPSTREAM_MD5);
            assert_eq!(game_info_with_platform(&path, SATURN).unwrap(), info);
        }
    }
}

#[test]
fn separate_files_and_shared_audio_gaps_do_not_select_a_later_decoy() {
    let tree = TempTree::new();
    let mut disc = header();
    disc.resize(2048, 0);
    let mut decoy = disc.clone();
    decoy[511] ^= 1;
    tree.file("album/音楽/Track 01.bin", &disc);
    tree.file("album/audio.bin", &[0; 2352]);
    tree.file("album/decoy.bin", &decoy);
    let sheet = tree.file(
        "album/game.cue",
        "FILE \"音楽/Track 01.bin\" BINARY\r\nTRACK 01 MODE1/2048\r\nPREGAP 00:02:00\r\nINDEX 01 00:00:00\r\n\
         FILE \"audio.bin\" BINARY\r\nTRACK 02 AUDIO\r\nINDEX 01 00:00:00\r\n\
         FILE \"decoy.bin\" BINARY\r\nTRACK 03 MODE1/2048\r\nINDEX 01 00:00:00\r\n".as_bytes(),
    );
    check_disc(&sheet, UPSTREAM_MD5);
    tree.file("album/音楽/Track 01.bin", &[0; 2048]);
    reject_disc(&sheet);

    disc.resize(2048 + 4 * 2352, 0xa5);
    disc.extend_from_slice(&decoy);
    let sheet = track_cue(
        &tree,
        "MODE1/2048",
        "INDEX 01 00:00:00\nTRACK 02 AUDIO\nINDEX 00 00:00:01\nINDEX 01 00:00:02\n\
         TRACK 03 AUDIO\nINDEX 00 00:00:03\nINDEX 01 00:00:04\nTRACK 04 MODE1/2048\nINDEX 01 00:00:05",
        &disc,
    );
    check_disc(&sheet, UPSTREAM_MD5);
}

#[test]
fn only_track_one_at_absolute_zero_is_eligible() {
    let tree = TempTree::new();
    let sheet = tree.file(
        "missing.cue",
        b"FILE \"absent.bin\" BINARY\nTRACK 01 MODE1/2048\nINDEX 01 00:00:00\n",
    );
    check_reference_rejects(&sheet, "39");
    check_reference_rejects(&sheet, "0");
    assert_eq!(game_info(&sheet).unwrap_err().kind(), ErrorKind::Io);
    assert_eq!(
        game_info_with_platform(&sheet, SATURN).unwrap_err().kind(),
        ErrorKind::Io
    );

    tree.file("track.bin", &header());
    reject_disc(&tree.file(
        "number.cue",
        b"FILE \"track.bin\" BINARY\nTRACK 02 MODE1/2048\nINDEX 01 00:00:00\n",
    ));
    reject_disc(&track_cue(&tree, "AUDIO", "INDEX 01 00:00:00", &[0; 2352]));
    let mut disc = vec![0; 2048];
    disc.extend_from_slice(&header());
    // Absolute zero is outside the track, so the C read would return zero bytes.
    let sheet = track_cue(&tree, "MODE1/2048", "INDEX 01 00:00:01", &disc);
    assert_eq!(
        game_info_with_platform(&sheet, SATURN).unwrap_err().kind(),
        ErrorKind::UnsupportedMedia
    );
    assert!(game_info(&sheet).is_err());
}

#[test]
fn an_unrelated_broken_audio_tail_does_not_invalidate_a_complete_header() {
    let tree = TempTree::new();
    let mut disc = header();
    disc.resize(2048, 0);
    for (tail, kind) in [
        (
            "FILE \"audio.bin\" BINARY\nTRACK 02 AUDIO",
            ErrorKind::MalformedMedia,
        ),
        (
            "FILE \"audio.bin\" BINARY\nTRACK 02 AUDIO\nINDEX 01 00:60:00",
            ErrorKind::MalformedMedia,
        ),
        (
            "TRACK 02 AUDIO\nINDEX 00 00:00:02\nINDEX 01 00:00:03",
            ErrorKind::TruncatedContent,
        ),
    ] {
        let sheet = track_cue(
            &tree,
            "MODE1/2048",
            &format!("INDEX 01 00:00:00\n{tail}"),
            &disc,
        );
        check_disc(&sheet, UPSTREAM_MD5);
        // A filesystem consumer still requires the complete, valid range.
        assert_eq!(
            game_info_with_platform(&sheet, Platform::PlayStation)
                .unwrap_err()
                .kind(),
            kind
        );
    }
}

#[test]
fn track_one_sector_zero_is_not_the_first_data_track_or_index_one() {
    let tree = TempTree::new();
    let mut data = [0; 4096];
    data[2048..2560].copy_from_slice(&header());
    tree.file("data.bin", &data);
    let sheet = tree.file(
        "stored.cue",
        b"FILE \"data.bin\" BINARY\nTRACK 01 MODE1/2048\nINDEX 00 00:00:00\nINDEX 01 00:00:01\n",
    );
    reject_disc(&sheet);
    data.rotate_left(2048);
    tree.file("data.bin", &data);
    check_disc(&sheet, UPSTREAM_MD5);

    tree.file("audio.bin", &[0; 2352]);
    let sheet = tree.file(
        "audio.cue",
        b"FILE \"audio.bin\" BINARY\nTRACK 01 AUDIO\nINDEX 01 00:00:00\nFILE \"data.bin\" BINARY\nTRACK 02 MODE1/2048\nINDEX 01 00:00:00\n",
    );
    reject_disc(&sheet);
}

#[test]
fn incomplete_header_is_not_zero_padded_or_read_from_the_next_track() {
    let tree = TempTree::new();
    // The C hasher ignores short reads into an uninitialized buffer. There is
    // no deterministic reference digest for these inputs.
    for len in [0, 15, 16, 511] {
        let path = cue(&tree, &header()[..len]);
        assert_eq!(
            generate_hash_with_platform(&path, SATURN)
                .unwrap_err()
                .kind(),
            ErrorKind::TruncatedContent
        );
        assert!(game_info(&path).is_err());
    }
    let mut sector = header();
    sector.resize(2352, 0);
    tree.file("game.bin", &sector);
    let path = tree.file(
        "empty.cue",
        b"FILE \"game.bin\" BINARY\nTRACK 01 MODE1/2048\nINDEX 01 00:00:00\nTRACK 02 AUDIO\nINDEX 01 00:00:00\n",
    );
    assert_eq!(
        generate_hash_with_platform(&path, SATURN)
            .unwrap_err()
            .kind(),
        ErrorKind::TruncatedContent
    );
}

#[test]
fn playstation_precedence_requires_a_hashable_game() {
    let iso = write_iso(crate::ps2_files());
    iso.overwrite(0, &header());
    let ps2 = game_info_with_platform(iso.path(), Platform::PlayStation2).unwrap();
    check_reference(iso.path(), "0", &ps2.identity_md5);
    assert_eq!(game_info(iso.path()).unwrap(), ps2);
    check_explicit(iso.path(), UPSTREAM_MD5);

    iso.overwrite(20 * 2048, &[1]);
    check_disc(iso.path(), UPSTREAM_MD5);
    assert!(generate_hash_with_platform(iso.path(), Platform::PlayStation2).is_err());
}

#[test]
fn saturn_competes_only_with_earlier_algorithms_for_the_container() {
    let tree = TempTree::new();
    let ps1 = write_iso(vec![IsoFile::new("PSX.EXE", crate::ps1_executable())]);
    ps1.overwrite(0, &header());
    check_disc(ps1.path(), UPSTREAM_MD5);
    let sheet = cue(&tree, &std::fs::read(ps1.path()).unwrap());
    let info = game_info_with_platform(&sheet, Platform::PlayStation).unwrap();
    check_reference(&sheet, "0", &info.identity_md5);
    assert_eq!(game_info(&sheet).unwrap(), info);
    check_explicit(&sheet, UPSTREAM_MD5);

    let case = super::psp::cases().remove(0);
    let psp = write_iso(case.files);
    psp.overwrite(0, &header());
    check_reference(psp.path(), "0", case.expected);
    let info = game_info(psp.path()).unwrap();
    assert_eq!(info.platform, Some(Platform::PlayStationPortable));
    assert_eq!(info.identity_md5, case.expected);
    check_explicit(psp.path(), UPSTREAM_MD5);
    check_disc(
        &cue(&tree, &std::fs::read(psp.path()).unwrap()),
        UPSTREAM_MD5,
    );
}

#[test]
fn saturn_iso_precedes_nintendo_magic_and_genesis_system_names() {
    let tree = TempTree::new();
    for (offset, marker) in [
        (0x18, &b"\x5d\x1c\x9e\xa3"[..]),
        (0x1c, &b"\xc2\x33\x9f\x3d"[..]),
        (0x100, &b"SEGA MEGA DRIVE"[..]),
    ] {
        let mut image = header();
        image[offset..offset + marker.len()].copy_from_slice(marker);
        let expected = hex::encode(Md5::digest(&image));
        image.resize(2048, 0);
        check_disc(&tree.file("hybrid.iso", &image), &expected);
    }
}

#[test]
fn small_bin_identification_is_content_based_across_the_iterator_threshold() {
    let tree = TempTree::new();
    let bin = tree.file("game.bin", &header());
    let file = std::fs::OpenOptions::new().write(true).open(&bin).unwrap();
    file.set_len(32 * 1024 * 1024).unwrap();
    let info = check_explicit(&bin, UPSTREAM_MD5);
    assert_eq!(game_info(&bin).unwrap(), info);
    assert_eq!(generate_hash(&bin).unwrap(), UPSTREAM_MD5);
    if std::env::var_os("RCHEEVOS_REFERENCE").is_some() {
        // A raw cartridge selector streams the whole 32 MiB without disc probing.
        let generic = generate_hash_with_platform(&bin, Platform::MegaDrive).unwrap();
        assert_ne!(generic, UPSTREAM_MD5);
        check_reference(&bin, "0", &generic);
    }
    file.set_len(32 * 1024 * 1024 + 2048).unwrap();
    check_disc(&bin, UPSTREAM_MD5);
}

#[test]
fn a_playlist_never_switches_to_a_second_valid_saturn_disc() {
    let tree = TempTree::new();
    let mut image = header();
    image.resize(2048, 0);
    tree.file("disc 1.iso", &image);
    image[511] ^= 1;
    let second = hex::encode(Md5::digest(&image[..512]));
    tree.file("disc 2.iso", &image);
    for (entries, expected) in [
        ("disc 1.iso\ndisc 2.iso\n", UPSTREAM_MD5),
        ("disc 2.iso\ndisc 1.iso\n", second.as_str()),
    ] {
        check_disc(&tree.file("game.m3u", entries.as_bytes()), expected);
    }
    let missing = tree.file("game.m3u", b"missing.iso\ndisc 2.iso\n");
    check_reference_rejects(&missing, "39");
    check_reference_rejects(&missing, "0");
    assert_eq!(game_info(&missing).unwrap_err().kind(), ErrorKind::Io);
    assert_eq!(
        generate_hash_with_platform(&missing, SATURN)
            .unwrap_err()
            .kind(),
        ErrorKind::Io
    );
}

#[test]
fn explicit_selection_overrides_hints_and_img_fallback() {
    let tree = TempTree::new();
    let mut image = header();
    image.resize(2048, 0xa5);
    for name in ["game.img", "game.pbp", "game.md", "game"] {
        let path = tree.file(name, &image);
        check_explicit(&path, UPSTREAM_MD5);
    }
    let img = tree.root().join("game.img");
    let info = game_info(&img).unwrap();
    assert_eq!(info.platform, None);
    assert_eq!(info.identity_md5, file_md5(&img));
    assert_eq!(
        game_info(&tree.root().join("game.md")).unwrap().platform,
        Some(Platform::MegaDrive)
    );
}

#[test]
fn cli_and_playlist_follow_the_first_relative_cue_only() {
    let tree = TempTree::new();
    tree.file("discs/game.bin", &header());
    tree.file(
        "discs/game.cue",
        b"FILE \"game.bin\" BINARY\nTRACK 01 MODE1/2048\nINDEX 01 00:00:00\n",
    );
    let playlist = tree.file("games.m3u", b"#EXTM3U\r\ndiscs/game.cue\r\nmissing.iso\n");
    check_disc(&playlist, UPSTREAM_MD5);
    let invalid = cue(&tree, &[0; 512]);
    for args in [&[][..], &["--platform", "saturn"][..]] {
        let run = |path: &Path| {
            Command::new(env!("CARGO_BIN_EXE_game-anatomy"))
                .args(args)
                .arg(path)
                .output()
                .unwrap()
        };
        let output = run(&playlist);
        assert!(output.status.success(), "{:?}", output.stderr);
        assert_eq!(output.stdout, format!("{UPSTREAM_MD5}\n").as_bytes());
        let output = run(&invalid);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
    }
}
