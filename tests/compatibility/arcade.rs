use std::path::Path;
use std::process::Command;

use super::check_reference;
use crate::common::{TempTree, write_bytes};
use game_anatomy::{
    ErrorKind, GameInfo, Platform, game_info, game_info_with_platform, generate_hash_with_platform,
};

fn arcade_info(expected: &str) -> GameInfo {
    GameInfo {
        platform: Some(Platform::Arcade),
        serial: None,
        identity_md5: expected.into(),
        file_crc32: None,
        file_md5: None,
    }
}

fn check_arcade(path: &Path, expected: &str) {
    check_reference(path, "27", expected);
    assert_eq!(
        game_info_with_platform(path, Platform::Arcade).unwrap(),
        arcade_info(expected),
        "{}",
        path.display()
    );
}

#[test]
fn archives_need_only_the_romset_name() {
    let tree = TempTree::new();

    for name in ["roms/game.zIp", r"roms\game.7Z"] {
        let path = tree.file(name, b"not an archive");
        let expected = "c8d46d341bea4fd5bff866a65ff8aea9";
        check_reference(&path, "0", expected);
        assert_eq!(game_info(&path).unwrap(), arcade_info(expected));
    }
}

#[test]
fn fbneo_subsystems_use_the_exact_immediate_folder_in_lowercase() {
    let tree = TempTree::new();

    // Upstream test_rc_hash_rom.c's arcade vectors, including the short aliases.
    for (subsystem, expected) in [
        ("CHF", "6ef57f16562ea0c7f49d93853b313e32"),
        ("channelf", "7b6506637a0cc79bd1d24a43a34fa3b9"),
        ("coleco", "c546f63ae7de98add4b9f221a4749260"),
        ("colecovision", "47279207b94dbf2a45cb13efa56d685e"),
        ("msx", "59ab85f6b56324fd81b4e324b804c29f"),
        ("msx1", "33328d832dcb0854383cdd4a4565c459"),
        ("pce", "c414a783f3983bbe2e9e01d9d5320c7e"),
        ("pcengine", "49370c3cbe98bdcdce545c68379487db"),
        ("sgx", "db545ab29694bfda1010317d4bac83b8"),
        ("supergrafx", "5665c9ef4c2f6609d8e420c4d86ba692"),
        ("tg16", "8b6c5c2e54915be2cdba63973862e143"),
        ("fds", "c0c135a97e8c577cfdf9204823ff211f"),
        ("gamegear", "f6f471e952b8103032b723f57bdbe767"),
        // Unlike "sms", "gg" is not an FBNeo subsystem prefix.
        ("gg", "c8d46d341bea4fd5bff866a65ff8aea9"),
        ("mastersystem", "f4805afe0ff5647140a26bd0a1057373"),
        ("sms", "43f35f575dead94dd2f42f9caf69fe5a"),
        ("megadriv", "f99d0aaf12ba3eb6ced9878c76692c63"),
        ("megadrive", "73eb5d7034b382093b1d36414d9e84e4"),
        ("genesis", "b62f810c63e1cba7f5b7569643bec236"),
        ("sg1000", "e8f6c711c4371f09537b4f2a7a304d6c"),
        ("spectrum", "a5f62157b2617bd728c4b1bc885c29e9"),
        ("ngp", "d4133b74c4e57274ca514e27a370dcb6"),
        ("NeS", "9b7aad36b365712fc93728088de4c209"),
        ("Neocd", "3883cb88a3d4606f2630fa851096e469"),
        ("zxspectrum", "6905e7fcf66347975c0de24e81734653"),
        ("snes", "c8d46d341bea4fd5bff866a65ff8aea9"),
    ] {
        let path = tree.file(format!(r"roms/{subsystem}\game.zip"), b"");
        check_arcade(&path, expected);
        check_reference(&path, "0", expected);
        assert_eq!(
            game_info(&path).unwrap(),
            arcade_info(expected),
            "{subsystem}"
        );
    }
}

#[test]
fn set_location_not_path_spelling_selects_the_subsystem() {
    let tree = TempTree::new();
    tree.dir(r"roms\NES/game");
    tree.dir("NES/sub");

    for name in ["NES/game.", "NES/game.zip", "NES/Game.v1.7z"] {
        tree.file(name, b"");
    }

    // The selected set name and subsystem come from the first playlist entry.
    tree.file("NES/game.m3u", b"Game.v1.7z\n");

    for (spelling, location, expected) in [
        // Extracted romset folder: no extension, so even NES is ignored.
        (
            r"roms\NES/game",
            r"roms\NES/game",
            "c8d46d341bea4fd5bff866a65ff8aea9",
        ),
        (
            r"roms\NES/game/",
            r"roms\NES/game",
            "c8d46d341bea4fd5bff866a65ff8aea9",
        ),
        // A trailing dot belongs to the extracted set's name.
        ("NES/game.", "NES/game.", "1e4cf4acf39bbd9c867666d1108f2a65"),
        (
            "NES/game.zip",
            "NES/game.zip",
            "9b7aad36b365712fc93728088de4c209",
        ),
        (
            "NES//game.zip",
            "NES/game.zip",
            "9b7aad36b365712fc93728088de4c209",
        ),
        (
            "NES/./game.zip",
            "NES/game.zip",
            "9b7aad36b365712fc93728088de4c209",
        ),
        (
            "NES/sub/../game.zip",
            "NES/game.zip",
            "9b7aad36b365712fc93728088de4c209",
        ),
        (
            "NES/Game.v1.7z",
            "NES/Game.v1.7z",
            "811f7bab8c5ae7f2249307b6618bbe67",
        ),
        (
            "NES/game.m3u",
            "NES/game.m3u",
            "811f7bab8c5ae7f2249307b6618bbe67",
        ),
    ] {
        // rcheevos sees the normalized path an emulator passes.
        check_reference(&tree.root().join(location), "27", expected);
        assert_eq!(
            game_info_with_platform(&tree.root().join(spelling), Platform::Arcade).unwrap(),
            arcade_info(expected),
            "{spelling}"
        );
    }
}

#[test]
fn relative_spellings_resolve_against_the_current_directory() {
    let tree = TempTree::new();
    let archive = tree.file("genesis/sonic2.zip", b"");
    let extracted = tree.dir("genesis/sf2set");
    let prefixed = "67b767dd865c301cb614da90ec994dee";
    let bare = "8e8c8a0821c9f47efeec1797b328e93d";
    check_reference(&archive, "27", prefixed);
    check_reference(&extracted, "27", bare);

    for (directory, args, expected) in [
        ("genesis", &["sonic2.zip"][..], prefixed),
        ("genesis", &["./sonic2.zip"], prefixed),
        ("genesis/sf2set", &["../sonic2.zip"], prefixed),
        (
            "genesis/sf2set",
            &["--platform", "arcade", "../../genesis/sonic2.zip"],
            prefixed,
        ),
        ("genesis", &["--platform", "arcade", "sf2set/"], bare),
        ("genesis/sf2set", &["--platform", "arcade", "."], bare),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_game-anatomy"))
            .args(args)
            .current_dir(tree.root().join(directory))
            .output()
            .expect("run game-anatomy");

        assert!(
            output.status.success(),
            "{args:?} in {directory}: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            expected,
            "{args:?} in {directory}"
        );
    }
}

#[test]
fn sets_must_exist_and_have_a_name() {
    let tree = TempTree::new();
    let error_kind = |path: &Path| {
        game_info_with_platform(path, Platform::Arcade)
            .unwrap_err()
            .kind()
    };

    let missing = tree.root().join("NES/game.zip");

    assert_eq!(game_info(&missing).unwrap_err().kind(), ErrorKind::Io);
    assert_eq!(error_kind(&missing), ErrorKind::Io);
    assert_eq!(error_kind(&tree.root().join("game")), ErrorKind::Io);

    for name in [".zip", "NES/.7z"] {
        let unnamed = tree.file(name, b"");

        assert_eq!(
            game_info(&unnamed).unwrap_err().kind(),
            ErrorKind::MissingContent
        );
    }

    assert_eq!(error_kind(Path::new("/")), ErrorKind::MissingContent);
}

// APFS and other UTF-8-only filesystems cannot store this name.
#[cfg(target_os = "linux")]
#[test]
fn basename_hashes_the_original_filesystem_bytes() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let tree = TempTree::new();
    let path = tree.file(OsStr::from_bytes(b"bad\xffname.zip"), b"");
    check_arcade(&path, "6452990d2f1c1cf6e6569ec0f52cdaa8");
}

#[test]
fn subsystem_is_omitted_when_prefixed_stem_reaches_128_bytes() {
    let tree = TempTree::new();

    for (length, expected) in [
        (123, "7dbb46d7181a53d33b82e67c91422999"),
        (124, "544b0b8d73282208e441e7c97e4f5299"),
    ] {
        let path = tree.file(format!("NES/{}.zip", "0".repeat(length)), b"");
        check_arcade(&path, expected);
    }
}

#[test]
fn neo_carts_ignore_the_header_and_require_at_least_one_payload_byte() {
    let cart = write_bytes("NeO", b"NEO\x01");
    let error_kind = || game_info(cart.path()).unwrap_err().kind();
    assert_eq!(error_kind(), ErrorKind::TruncatedContent);

    cart.overwrite(4095, &[0]);
    assert_eq!(error_kind(), ErrorKind::MissingContent);

    cart.overwrite(4096, b"a");
    let expected = "0cc175b9c0f1b6a831c399e269772661";
    check_reference(cart.path(), "0", expected);
    assert_eq!(game_info(cart.path()).unwrap(), arcade_info(expected));
    cart.overwrite(4, &[0xff; 16]); // inconsistent section sizes are ignored too
    cart.overwrite(44, b"different tool metadata");
    check_arcade(cart.path(), expected);

    cart.overwrite(3, &[2]);
    assert_eq!(error_kind(), ErrorKind::MalformedMedia);
}

#[test]
fn neo_ngh_uses_the_container_or_recognized_program_header_not_the_filename() {
    let mut image = vec![0; 4096 + 0x200];
    image[..4].copy_from_slice(b"NEO\x01");
    image[4..8].copy_from_slice(&0x200_u32.to_le_bytes());

    // Word-swapped "NEO-GEO" signature and NGH 005 in the program ROM.
    image[4096 + 0x100..4096 + 0x10a].copy_from_slice(b"EN-OEG\0O\x05\0");

    let cart = write_bytes("neo", &image);
    let info = game_info(cart.path()).unwrap();

    assert_eq!(info.serial.as_deref(), Some("005"));

    cart.overwrite(0x28, &0x253_u32.to_le_bytes());
    let tagged = game_info_with_platform(cart.path(), Platform::Arcade).unwrap();

    assert_eq!(tagged.serial.as_deref(), Some("253"));
    assert_eq!(tagged.identity_md5, info.identity_md5);
    assert_eq!(tagged.file_crc32, None);
    assert_eq!(tagged.file_md5, None);
}

#[test]
fn neo_payload_cap_starts_after_the_header() {
    let cart = write_bytes("neo", b"NEO\x01");
    // Final included byte is nonzero, as are the first 17 excluded bytes.
    cart.overwrite(4096 + 64 * 1024 * 1024 - 1, &[0x7f; 18]);
    let expected = "43d04384a2a9dc10a01de7e82c363488";
    check_reference(cart.path(), "27", expected);
    assert_eq!(
        generate_hash_with_platform(cart.path(), Platform::Arcade).unwrap(),
        expected
    );
}
