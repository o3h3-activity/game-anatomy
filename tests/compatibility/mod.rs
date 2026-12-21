//! Synthetic, redistributable vectors checked against the pinned stock C hasher.
//! `tests/reference/compare.py` enables live comparisons; normal tests use the
//! same literal known hashes without needing a network connection or C compiler.

mod arcade;
mod game_boy;
mod img;
mod mega_drive;
mod n64;
mod nds;
mod nes;
mod playlists;
mod ps1;
mod ps2;
mod psp;
mod snes;
mod wii;

use std::path::Path;
use std::process::Command;

use crate::common::{IsoFile, write_bytes, write_iso};
use game_anatomy::game_info;

struct Case {
    name: &'static str,
    console_id: u32,
    files: Vec<IsoFile>,
    expected: &'static str,
    serial: Option<&'static str>,
}

#[test]
fn ps1_known_hashes_and_track_layouts() {
    check_cases(ps1::cases());
}

#[test]
fn ps2_known_hashes_and_track_layouts() {
    check_cases(ps2::cases());
}

#[test]
fn psp_known_hashes_and_boot_selection() {
    check_cases(psp::cases());
}

#[test]
fn missing_boot_targets_are_not_replaced_by_decoys() {
    let reference = std::env::var_os("RCHEEVOS_REFERENCE");

    let cases = [
        (
            "PS2 missing BOOT2 target",
            21,
            vec![
                IsoFile::new("SYSTEM.CNF", b"BOOT2 = cdrom0:\\MISSING.ELF;1\n".to_vec()),
                IsoFile::new("SLUS_000.00", b"\x7fELFnot the boot target".to_vec()),
            ],
        ),
        (
            "PSP missing SYSDIR/EBOOT.BIN",
            41,
            vec![
                IsoFile::new("PSP_GAME/PARAM.SFO", b"\0PSFmetadata".to_vec()),
                IsoFile::new("PSP_GAME/SYSDIR/BOOT.BIN", b"wrong executable".to_vec()),
                IsoFile::new("EBOOT.BIN", b"wrong directory".to_vec()),
            ],
        ),
    ];

    for (name, console_id, files) in cases {
        let iso = write_iso(files);

        if let Some(reference) = &reference {
            let result = Command::new(reference)
                .arg(console_id.to_string())
                .arg(iso.path())
                .output()
                .expect("run pinned rcheevos reference driver");

            assert_eq!(
                result.status.code(),
                Some(1),
                "{name}: reference must reject"
            );

            assert!(
                result.stdout.is_empty(),
                "{name}: reference must emit no hash"
            );
        }

        assert!(game_info(iso.path()).is_err(), "{name}: must reject");
    }
}

/// Compares a known hash with the pinned rcheevos reference for one console ID
/// (`0` = automatic selection) when `RCHEEVOS_REFERENCE` is set.
fn check_reference(path: &Path, console_id: &str, expected: &str) {
    if let Some(reference) = std::env::var_os("RCHEEVOS_REFERENCE") {
        let result = Command::new(reference)
            .arg(console_id)
            .arg(path)
            .output()
            .expect("run pinned rcheevos reference");

        assert!(
            result.status.success(),
            "reference failed: {}",
            String::from_utf8_lossy(&result.stderr)
        );

        assert_eq!(
            String::from_utf8(result.stdout).unwrap().trim(),
            expected,
            "pinned reference (console {console_id}) vs known hash for {}",
            path.display()
        );
    }
}

fn check_cases(cases: Vec<Case>) {
    let reference = std::env::var_os("RCHEEVOS_REFERENCE");

    for mut case in cases {
        let iso = write_iso(std::mem::take(&mut case.files));
        check_image(&case, "ISO", iso.path(), reference.as_deref());

        if case.console_id != 41 {
            let cooked = std::fs::read(iso.path()).expect("read cooked fixture");

            for mode in [1, 2] {
                check_cd_layouts(&case, &cooked, mode, reference.as_deref());
            }
        }

        println!("{}: {}", case.name, case.expected);
    }
}

fn check_image(case: &Case, layout: &str, image: &Path, reference: Option<&std::ffi::OsStr>) {
    let context = format!("{} / {layout}", case.name);

    if let Some(reference) = reference {
        // Upstream's explicit PSP hasher bypasses playlist resolution; its
        // auto-detection iterator resolves M3U before selecting the PSP hasher.
        let console_id = if case.console_id == 41
            && image
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("m3u"))
        {
            0
        } else {
            case.console_id
        };

        let result = Command::new(reference)
            .arg(console_id.to_string())
            .arg(image)
            .output()
            .expect("run pinned rcheevos reference driver");

        assert!(
            result.status.success(),
            "{context}: reference failed: {}",
            String::from_utf8_lossy(&result.stderr)
        );

        assert_eq!(
            String::from_utf8(result.stdout)
                .expect("reference hash is UTF-8")
                .trim(),
            case.expected,
            "{context}: pinned reference vs known hash"
        );
    }

    let info = game_info(image).unwrap_or_else(|error| panic!("{context}: {error}"));
    assert_eq!(info.identity_md5, case.expected, "{context}: known hash");

    assert_eq!(
        info.retroachievements_platform_id(),
        case.console_id,
        "{context}: console"
    );

    assert_eq!(info.serial.as_deref(), case.serial, "{context}: serial");
}

fn raw_sectors(cooked: &[u8], mode: u8) -> Vec<u8> {
    let mut raw = vec![0; cooked.len() / 2048 * 2352];
    let offset = if mode == 1 { 16 } else { 24 };

    for (index, payload) in cooked.as_chunks::<2048>().0.iter().enumerate() {
        let sector = &mut raw[index * 2352..(index + 1) * 2352];
        sector[1..11].fill(0xff);
        // BCD absolute MSF address: logical sector zero is 00:02:00.
        let address = index + 150;

        for (byte, value) in
            sector[12..15]
                .iter_mut()
                .zip([address / (60 * 75), address / 75 % 60, address % 75])
        {
            *byte = (((value / 10) << 4) | (value % 10)) as u8;
        }

        sector[15] = mode;
        sector[offset..offset + 2048].copy_from_slice(payload);
    }

    raw
}

fn msf(frames: usize) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        frames / (60 * 75),
        frames / 75 % 60,
        frames % 75
    )
}

fn check_cd_layouts(case: &Case, cooked: &[u8], mode: u8, reference: Option<&std::ffi::OsStr>) {
    let raw = raw_sectors(cooked, mode);
    let bin = write_bytes("bin", &raw);
    check_image(case, &format!("MODE{mode}/2352 BIN"), bin.path(), reference);

    // Track 1 contains data; the following audio track has both a stored
    // INDEX 00 pregap and program area. Neither contributes to the hash.
    let frames = cooked.len() / 2048;

    let mut combined = raw.clone();
    combined.extend_from_slice(&vec![0xa7; 160 * 2352]);
    let mixed = write_bytes("bin", &combined);

    let cue = write_bytes(
        "cue",
        format!(
            "FILE \"{}\" BINARY\n  TRACK 01 MODE{mode}/2352\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    INDEX 00 {}\n    INDEX 01 {}\n",
            mixed.path().file_name().unwrap().to_str().unwrap(),
            msf(frames),
            msf(150 + frames),
        ).as_bytes(),
    );

    check_image(
        case,
        &format!("MODE{mode} shared-file mixed-mode CUE"),
        cue.path(),
        reference,
    );

    // Separate FILE offsets reset to zero. A second data track is deliberately
    // present after the audio: the selected game must still come from track 1.
    let audio = write_bytes("bin", &vec![0xa7; 160 * 2352]);

    let decoy = write_iso(vec![IsoFile::new(
        "NOT_GAME.DAT",
        b"later data track".to_vec(),
    )]);

    let decoy_raw = write_bytes(
        "bin",
        &raw_sectors(&std::fs::read(decoy.path()).unwrap(), mode),
    );

    let cue = write_bytes(
        "cue",
        format!(
            "FILE \"{}\" BINARY\n  TRACK 01 MODE{mode}/2352\n    PREGAP 00:02:00\n    INDEX 01 00:00:00\nFILE \"{}\" BINARY\n  TRACK 02 AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\nFILE \"{}\" BINARY\n  TRACK 03 MODE{mode}/2352\n    INDEX 01 00:00:00\n",
            bin.path().file_name().unwrap().to_str().unwrap(),
            audio.path().file_name().unwrap().to_str().unwrap(),
            decoy_raw.path().file_name().unwrap().to_str().unwrap(),
        ).as_bytes(),
    );

    check_image(
        case,
        &format!("MODE{mode} separate-file multi-track CUE"),
        cue.path(),
        reference,
    );
}
