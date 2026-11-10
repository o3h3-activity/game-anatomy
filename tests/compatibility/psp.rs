use super::Case;
use crate::common::IsoFile;

const PSP_CONSOLE_ID: u32 = 41;

fn param_sfo(disc_id: &str) -> Vec<u8> {
    assert_eq!(disc_id.len(), 9, "fixture DISC_ID has the expected width");

    let mut data = Vec::with_capacity(56);
    data.extend_from_slice(b"\0PSF");

    for value in [0x101u32, 36, 44, 1] {
        data.extend_from_slice(&value.to_le_bytes());
    }

    data.extend_from_slice(&0u16.to_le_bytes());
    data.extend_from_slice(&0x0204u16.to_le_bytes());

    for value in [10u32, 12, 0] {
        data.extend_from_slice(&value.to_le_bytes());
    }

    data.extend_from_slice(b"DISC_ID\0");
    data.extend_from_slice(disc_id.as_bytes());
    data.extend_from_slice(b"\0\0\0");

    data
}

fn eboot_bin(marker: u8) -> Vec<u8> {
    let mut data = (0u32..6_151)
        .map(|offset| ((offset * 73) ^ (offset >> 5) ^ 0xa5) as u8)
        .collect::<Vec<_>>();

    data[6_150] = marker;

    data
}

fn boot_bin(marker: u8) -> Vec<u8> {
    (0u32..4_099)
        .map(|offset| marker.wrapping_add((offset * 29) as u8))
        .collect()
}

fn root_eboot_decoy() -> Vec<u8> {
    (0u32..2_055)
        .map(|offset| (offset as u8).wrapping_mul(17).wrapping_add(0x61))
        .collect()
}

fn icon0(marker: u8) -> Vec<u8> {
    (0u32..1_013)
        .map(|offset| marker.wrapping_add((offset * 11) as u8))
        .collect()
}

fn files(disc_id: &str, eboot_marker: u8, boot_marker: u8, icon_marker: u8) -> Vec<IsoFile> {
    vec![
        IsoFile::new("PSP_GAME/PARAM.SFO", param_sfo(disc_id)),
        IsoFile::new("PSP_GAME/SYSDIR/EBOOT.BIN", eboot_bin(eboot_marker)),
        IsoFile::new("PSP_GAME/SYSDIR/BOOT.BIN", boot_bin(boot_marker)),
        IsoFile::new("EBOOT.BIN", root_eboot_decoy()),
        IsoFile::new("PSP_GAME/ICON0.PNG", icon0(icon_marker)),
    ]
}

pub(super) fn cases() -> Vec<Case> {
    vec![
        Case {
            name: "psp_us_prefers_sysdir_eboot_over_decoys",
            console_id: PSP_CONSOLE_ID,
            files: files("ULUS10490", 0x3c, 0x19, 0x42),
            expected: "f00a2a327ad74e21467ec60e23a6755a",
            serial: Some("ULUS10490"),
        },
        Case {
            name: "psp_eu_param_sfo_changes_identity",
            console_id: PSP_CONSOLE_ID,
            files: files("ULES01000", 0x3c, 0x19, 0x42),
            expected: "2d12e34cd2a0c8b023a6e8f6b7ccd5e6",
            serial: Some("ULES01000"),
        },
        Case {
            name: "psp_jp_param_sfo_changes_identity",
            console_id: PSP_CONSOLE_ID,
            files: files("ULJM05500", 0x3c, 0x19, 0x42),
            expected: "25e0013ce74c4be5d00e95f46deeda11",
            serial: Some("ULJM05500"),
        },
        Case {
            name: "psp_ignores_boot_bin_and_metadata",
            console_id: PSP_CONSOLE_ID,
            files: files("ULUS10490", 0x3c, 0xd2, 0xb7),
            expected: "f00a2a327ad74e21467ec60e23a6755a",
            serial: Some("ULUS10490"),
        },
        Case {
            name: "psp_sysdir_eboot_changes_identity",
            console_id: PSP_CONSOLE_ID,
            files: files("ULUS10490", 0xc3, 0x19, 0x42),
            expected: "3c62f82127e04e9054e066ae0ec5f939",
            serial: Some("ULUS10490"),
        },
    ]
}
