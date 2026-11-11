use super::Case;
use crate::common::IsoFile;

fn elf_payload(length: usize, seed: u8) -> Vec<u8> {
    let mut payload = vec![0; length];

    for (index, byte) in payload.iter_mut().enumerate() {
        *byte = (index as u8)
            .wrapping_mul(37)
            .wrapping_add(seed)
            .rotate_left((index % 8) as u32);
    }

    payload[..4].copy_from_slice(b"\x7fELF");

    payload
}

pub(super) fn cases() -> Vec<Case> {
    vec![
        Case {
            name: "ps2_us_boot2_root_elf_full_file",
            console_id: 21,
            files: vec![
                IsoFile::new(
                    "SYSTEM.CNF",
                    b"VMODE = NTSC\nBOOT2 = cdrom0:\\SLUS_209.18;1\nVER = 1.00\n".to_vec(),
                ),
                IsoFile::new("SLUS_209.18", elf_payload(5153, 0x31)),
                IsoFile::new("SLUS_209.19", elf_payload(4099, 0x14)),
            ],
            expected: "c6b66fd7b6480342c0b3d6222e4ba919",
            serial: Some("SLUS_209.18"),
        },
        Case {
            name: "ps2_eu_boot2_nested_target_ignores_root_decoy",
            console_id: 21,
            files: vec![
                IsoFile::new(
                    "SYSTEM.CNF",
                    b"BOOT2=cdrom0:\\ALT\\SLES_541.73;3\nVMODE = PAL\n".to_vec(),
                ),
                IsoFile::new("SLES_541.73", elf_payload(6147, 0x27)),
                IsoFile::new("ALT/SLES_541.73", elf_payload(7301, 0x62)),
                IsoFile::new("ALT/SLES_541.74", elf_payload(4123, 0x48)),
            ],
            expected: "96b2cb0939cf49748f51bb961c611c73",
            serial: Some("SLES_541.73"),
        },
        Case {
            name: "ps2_jp_boot2_preserves_mixed_case_and_strips_version",
            console_id: 21,
            files: vec![
                IsoFile::new(
                    "SYSTEM.CNF",
                    b"BOOT2 = cdrom0:\\ReLeAsE\\sLpS_257.21;9\nVMODE = NTSC\n".to_vec(),
                ),
                IsoFile::new("SLPS_257.21", elf_payload(8171, 0x56)),
                IsoFile::new("release/SLPS_257.21", elf_payload(9219, 0x93)),
                IsoFile::new("release/SLPS_257.22", elf_payload(5131, 0x7c)),
            ],
            expected: "3cdfa2a62a0bdb1a4b2a2611ac817108",
            serial: Some("sLpS_257.21"),
        },
        Case {
            name: "ps2_boot2_device_prefix_is_optional",
            console_id: 21,
            files: vec![
                IsoFile::new(
                    "SYSTEM.CNF",
                    b"BOOT2 = \\SLUS_210.01;1\nVMODE = NTSC\n".to_vec(),
                ),
                IsoFile::new("SLUS_210.01", elf_payload(4111, 0x5d)),
            ],
            expected: "25617ab56e76950618849ffa75f94003",
            serial: Some("SLUS_210.01"),
        },
    ]
}
