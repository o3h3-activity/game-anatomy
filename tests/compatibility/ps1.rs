use super::Case;
use crate::common::IsoFile;

fn psx_executable(
    body_byte: u8,
    declared_body_size: u32,
    trailing_byte: u8,
    trailing_size: usize,
) -> Vec<u8> {
    let mut executable = vec![body_byte; 2048 + declared_body_size as usize];
    executable[..8].copy_from_slice(b"PS-X EXE");
    executable[0x1c..0x20].copy_from_slice(&declared_body_size.to_le_bytes());

    executable.extend(vec![trailing_byte; trailing_size]);

    executable
}

fn non_psx_executable() -> Vec<u8> {
    let mut executable = vec![b'J'; 5 * 2048 + 311];
    executable[..8].copy_from_slice(b"JAPAN-EX");

    executable
}

pub(super) fn cases() -> Vec<Case> {
    vec![
        Case {
            name: "ps1_us_boot_selects_named_executable_over_decoy",
            console_id: 12,
            files: vec![
                IsoFile::new("SYSTEM.CNF", b"BOOT = cdrom:\\SLUS_123.45;1\n".to_vec()),
                IsoFile::new("PSX.EXE", psx_executable(b'X', 0x1111, b'x', 333)),
                IsoFile::new("SLES_999.99", psx_executable(b'D', 0x1111, b'd', 333)),
                IsoFile::new("SLUS_123.45", psx_executable(b'U', 0x1703, b'u', 2305)),
            ],
            expected: "6e0e64f8e0bc981a93db962e973495e3",
            serial: Some("SLUS_123.45"),
        },
        Case {
            name: "ps1_eu_nested_mixed_case_boot_identity_omits_version",
            console_id: 12,
            files: vec![
                IsoFile::new(
                    "SYSTEM.CNF",
                    b"BOOT = cdrom:\\Release\\Europe\\sLeS_543.21;7\n".to_vec(),
                ),
                IsoFile::new(
                    "Release/Europe/sLeS_543.21",
                    psx_executable(b'E', 0x2321, b'e', 1667),
                ),
            ],
            expected: "54b30c2b04767c68fdeb80974c0b7c84",
            serial: Some("sLeS_543.21"),
        },
        Case {
            name: "ps1_jp_boot_hashes_named_non_psx_executable",
            console_id: 12,
            files: vec![
                IsoFile::new("SYSTEM.CNF", b"BOOT = cdrom:\\SLPS_246.80;3\n".to_vec()),
                IsoFile::new("SLPS_246.80", non_psx_executable()),
            ],
            expected: "e66f5773a8e983510006165cd573b989",
            serial: Some("SLPS_246.80"),
        },
        Case {
            name: "ps1_falls_back_to_root_executable_when_boot_is_unresolved",
            console_id: 12,
            files: vec![
                IsoFile::new("SYSTEM.CNF", b"BOOT = cdrom:\\MISSING.EXE;1\n".to_vec()),
                IsoFile::new("PSX.EXE", psx_executable(b'F', 0x1a2b, b'f', 2079)),
            ],
            expected: "0b24c0e52350f5c09cf9b0bebce3d5d3",
            serial: None,
        },
        Case {
            name: "ps1_tiny_non_psx_boot_executable_hashes_its_declared_bytes",
            console_id: 12,
            files: vec![
                IsoFile::new("SYSTEM.CNF", b"BOOT = cdrom:\\SLUS_007.77;1\n".to_vec()),
                IsoFile::new("SLUS_007.77", b"tiny-exe".to_vec()),
            ],
            expected: "dcb20dc16ec035f13137b94142b95852",
            serial: Some("SLUS_007.77"),
        },
        Case {
            name: "ps1_seven_byte_marker_selects_header_declared_size",
            console_id: 12,
            files: vec![
                IsoFile::new("SYSTEM.CNF", b"BOOT = cdrom:\\SCUS_944.26;1\n".to_vec()),
                IsoFile::new("SCUS_944.26", {
                    let mut executable = psx_executable(b'S', 0x0800, b's', 4096);
                    executable[7] = b'_';
                    executable
                }),
            ],
            expected: "07c553594d109290133442a0e93c139d",
            serial: Some("SCUS_944.26"),
        },
        Case {
            name: "ps1_lowercase_or_indented_boot_keys_fall_back_to_psx_exe",
            console_id: 12,
            files: vec![
                IsoFile::new(
                    "SYSTEM.CNF",
                    b"boot = cdrom:\\SLUS_123.45;1\n  BOOT = cdrom:\\SLUS_123.45;1\n".to_vec(),
                ),
                IsoFile::new("PSX.EXE", psx_executable(b'L', 0x0800, b'l', 100)),
                IsoFile::new("SLUS_123.45", psx_executable(b'U', 0x0800, b'u', 100)),
            ],
            expected: "19e34dbc4a884b32ca22bce03a41c6a3",
            serial: None,
        },
    ]
}
