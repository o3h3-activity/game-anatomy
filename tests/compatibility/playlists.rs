use super::{check_image, check_reference, check_reference_rejects, ps1, ps2, psp};
use crate::common::{write_bytes, write_iso};
use game_anatomy::{game_info, generate_hash};

#[test]
fn first_disc_supplies_hash_platform_and_serial() {
    for mut case in [
        ps1::cases().remove(0),
        ps2::cases().remove(0),
        psp::cases().remove(0),
    ] {
        let iso = write_iso(std::mem::take(&mut case.files));

        for (extension, entry) in [
            (
                "m3u",
                iso.path().file_name().unwrap().to_str().unwrap().to_owned(),
            ),
            ("M3U", iso.path().to_str().unwrap().to_owned()),
        ] {
            let playlist = write_bytes(
                extension,
                format!(
                    "#EXTM3U\r\n\r\n \t\r\n#EXTINF:0,Disc one\r\n{entry} \t\r\nmissing-disc.iso\n"
                )
                .as_bytes(),
            );

            check_image(&case, extension, playlist.path());
            // The stock ISO iterator includes PS2 and PSP but not PS1.
            if case.console_id != 12 {
                check_reference(playlist.path(), "0", case.expected);
            }
            assert_eq!(generate_hash(playlist.path()).unwrap(), case.expected);
        }
    }
}

#[test]
fn nested_playlists_and_cue_paths_are_relative_to_each_container() {
    let mut case = ps2::cases().remove(0);
    let iso = write_iso(std::mem::take(&mut case.files));

    let cue = write_bytes(
        "cue",
        format!(
            "FILE \"{}\" BINARY\n  TRACK 01 MODE1/2048\n    INDEX 01 00:00:00\n",
            iso.path().file_name().unwrap().to_str().unwrap()
        )
        .as_bytes(),
    );

    let inner = write_bytes("m3u", cue.path().file_name().unwrap().as_encoded_bytes());
    let outer = write_bytes("m3u", inner.path().file_name().unwrap().as_encoded_bytes());
    check_image(&case, "nested M3U/CUE", outer.path());
}

#[test]
fn empty_or_missing_first_disc_does_not_fall_through() {
    let mut case = ps2::cases().remove(0);
    let iso = write_iso(std::mem::take(&mut case.files));

    let contents = [
        String::new(),
        "#EXTM3U\r\n \t\r\n# only comments\n".into(),
        format!(
            "{}.missing\n{}\n",
            iso.path().display(),
            iso.path().display()
        ),
        format!("{}\n{}\n", "#".repeat(1023), iso.path().display()),
        // Upstream preserves leading whitespace and does not strip quotes.
        format!(" {}\n", iso.path().display()),
        format!("\"{}\"\n", iso.path().display()),
    ];

    for contents in contents {
        let playlist = write_bytes("m3u", contents.as_bytes());

        check_reference_rejects(playlist.path(), &case.console_id.to_string());

        assert!(game_info(playlist.path()).is_err());
        assert!(generate_hash(playlist.path()).is_err());
    }
}

#[test]
fn playlist_cycles_are_errors() {
    let playlist = write_bytes("m3u", b"");
    std::fs::write(
        playlist.path(),
        playlist.path().as_os_str().as_encoded_bytes(),
    )
    .unwrap();

    assert!(generate_hash(playlist.path()).is_err());
}
