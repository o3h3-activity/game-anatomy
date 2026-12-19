use iso9660::DirEntry;
use md5::{Digest, Md5};

use crate::HashError;
use crate::media::TargetedIso;

/// rcheevos reads at most this many bytes of `SYSTEM.CNF`'s first sector.
const SYSTEM_CNF_BYTES: usize = 2047;
/// rcheevos copies boot names into a 64-byte C string.
const MAX_BOOT_NAME_BYTES: usize = 63;

pub(crate) fn hash_named_entry(
    iso: &mut TargetedIso<'_>,
    identity_name: &[u8],
    entry: &DirEntry,
    selected: u64,
) -> Result<String, HashError> {
    let mut md5 = Md5::new();
    md5.update(identity_name);

    iso.stream_entry(entry, selected, |bytes| md5.update(bytes))
        .map_err(|error| {
            HashError::io(
                format!(
                    "cannot supply all {selected} selected bytes from {}",
                    String::from_utf8_lossy(identity_name)
                ),
                error,
            )
        })?;

    Ok(hex::encode(md5.finalize()))
}

/// The C-string view of `SYSTEM.CNF` that rcheevos scans.
pub(crate) struct SystemCnf {
    text: Vec<u8>,
}

/// The boot directive keys and device prefixes rcheevos recognizes.
#[derive(Clone, Copy)]
pub(crate) enum BootKey {
    /// PlayStation `BOOT = cdrom:\NAME;1`.
    Boot,
    /// PlayStation 2 `BOOT2 = cdrom0:\NAME;1`.
    Boot2,
}

impl BootKey {
    const fn key(self) -> &'static [u8] {
        match self {
            Self::Boot => b"BOOT",
            Self::Boot2 => b"BOOT2",
        }
    }

    const fn device_prefix(self) -> &'static [u8] {
        match self {
            Self::Boot => b"cdrom:",
            Self::Boot2 => b"cdrom0:",
        }
    }
}

/// C `isspace` in the "C" locale, which includes vertical tab.
fn is_c_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

fn skip_c_space(text: &[u8], mut position: usize) -> usize {
    while text.get(position).copied().is_some_and(is_c_space) {
        position += 1;
    }

    position
}

impl SystemCnf {
    fn parse(sector: &[u8]) -> Self {
        let text = &sector[..sector.len().min(SYSTEM_CNF_BYTES)];
        let end = text
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(text.len());

        Self {
            text: text[..end].to_vec(),
        }
    }

    /// Raw boot name bytes from the first line starting with `key` followed
    /// by `=`, mirroring rcheevos `rc_hash_find_playstation_executable`: the
    /// key is case-sensitive and must start a line, the device prefix is
    /// optional, only leading backslashes are stripped, and the name ends at
    /// whitespace or `;`.
    pub(crate) fn boot_name(&self, key: BootKey) -> Option<&[u8]> {
        let text = self.text.as_slice();
        let mut position = 0;

        while position < text.len() {
            if text[position..].starts_with(key.key()) {
                position = skip_c_space(text, position + key.key().len());

                if text.get(position) == Some(&b'=') {
                    position = skip_c_space(text, position + 1);

                    if text[position..].starts_with(key.device_prefix()) {
                        position += key.device_prefix().len();
                    }

                    while text.get(position) == Some(&b'\\') {
                        position += 1;
                    }

                    let start = position;

                    while text
                        .get(position)
                        .is_some_and(|byte| !is_c_space(*byte) && *byte != b';')
                    {
                        position += 1;
                    }

                    let name = &text[start..position];

                    return Some(&name[..name.len().min(MAX_BOOT_NAME_BYTES)]);
                }
            }

            position = text[position..]
                .iter()
                .position(|byte| *byte == b'\n')
                .map_or(text.len(), |offset| position + offset + 1);
        }

        None
    }

    /// Resolve the boot directive to a lookup path and the exact name bytes
    /// that enter the identity hash.
    pub(crate) fn boot_target(&self, key: BootKey) -> Option<BootTarget> {
        let identity_name = self.boot_name(key)?;

        // ISO 9660 names are ASCII and never contain `/`; rcheevos treats `/`
        // as part of the name, so such targets cannot resolve there either.
        let lookup_name = std::str::from_utf8(identity_name)
            .ok()
            .filter(|name| !name.is_empty() && !name.contains('/'))?;

        Some(BootTarget {
            lookup_name: lookup_name.to_owned(),
            identity_name: identity_name.to_vec(),
        })
    }
}

pub(crate) struct BootTarget {
    pub(crate) lookup_name: String,
    pub(crate) identity_name: Vec<u8>,
}

pub(crate) fn system_cnf(iso: &mut TargetedIso<'_>) -> Result<Option<SystemCnf>, HashError> {
    let Some(entry) = iso.find_file("SYSTEM.CNF")? else {
        return Ok(None);
    };

    let sector = iso
        .read_first_sector(&entry)
        .map_err(|error| HashError::io("cannot read SYSTEM.CNF", error))?;

    Ok(Some(SystemCnf::parse(&sector)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boot(text: &[u8], key: BootKey) -> Option<Vec<u8>> {
        SystemCnf::parse(text).boot_name(key).map(<[u8]>::to_vec)
    }

    /// `(SYSTEM.CNF text, key, expected boot name bytes)`.
    type BootCase = (&'static [u8], BootKey, Option<&'static [u8]>);

    #[test]
    fn boot_names_follow_rcheevos_scanning_rules() {
        let cases: &[BootCase] = &[
            (
                b"BOOT = cdrom:\\SLUS_000.01;1\r\n",
                BootKey::Boot,
                Some(b"SLUS_000.01"),
            ),
            (
                b"BOOT=cdrom:SCES_123.45",
                BootKey::Boot,
                Some(b"SCES_123.45"),
            ),
            (
                b"BOOT2 = cdrom0:\\SLUS_200.02;1\n",
                BootKey::Boot2,
                Some(b"SLUS_200.02"),
            ),
            // The PS2 device prefix is optional, as in rcheevos.
            (
                b"BOOT2 = \\SLES_500.03;1\n",
                BootKey::Boot2,
                Some(b"SLES_500.03"),
            ),
            // BOOT does not match a BOOT2 line, and keys are case-sensitive.
            (b"BOOT2 = cdrom0:\\A;1\n", BootKey::Boot, None),
            (b"boot = cdrom:\\A;1\n", BootKey::Boot, None),
            // Keys must start a line; the first matching line wins.
            (
                b"  BOOT = cdrom:\\A;1\nBOOT = cdrom:\\B;1\nBOOT = cdrom:\\C;1\n",
                BootKey::Boot,
                Some(b"B"),
            ),
            // Subdirectories are preserved; `/` is not stripped.
            (
                b"BOOT = cdrom:\\DATA\\MAIN.EXE;1\n",
                BootKey::Boot,
                Some(b"DATA\\MAIN.EXE"),
            ),
            (b"BOOT = /MAIN.EXE\n", BootKey::Boot, Some(b"/MAIN.EXE")),
            // NUL ends the C string before later directives.
            (b"VMODE = NTSC\n\0BOOT = cdrom:\\A;1\n", BootKey::Boot, None),
            (b"BOOT = cdrom:\\NAME\0\0\0", BootKey::Boot, Some(b"NAME")),
            // Non-UTF-8 bytes are preserved raw.
            (
                b"BOOT = cdrom:\\\xff\xfe;1\n",
                BootKey::Boot,
                Some(b"\xff\xfe"),
            ),
        ];

        for (text, key, expected) in cases {
            assert_eq!(
                boot(text, *key).as_deref(),
                *expected,
                "{}",
                String::from_utf8_lossy(text)
            );
        }
    }

    #[test]
    fn boot_names_are_bounded_like_rcheevos() {
        let mut text = b"BOOT = cdrom:\\".to_vec();
        text.extend_from_slice(&[b'A'; 100]);
        assert_eq!(
            boot(&text, BootKey::Boot).unwrap().len(),
            MAX_BOOT_NAME_BYTES
        );

        // Only the first 2047 bytes of the sector are scanned.
        let mut sector = vec![b'\n'; SYSTEM_CNF_BYTES];
        sector.extend_from_slice(b"BOOT = cdrom:\\A;1\n");
        assert_eq!(boot(&sector, BootKey::Boot), None);
    }

    #[test]
    fn unresolvable_names_have_no_lookup_target() {
        for text in [
            &b"BOOT = /MAIN.EXE\n"[..],
            b"BOOT = cdrom:\\\xff;1\n",
            b"BOOT = cdrom:;1\n",
        ] {
            assert!(SystemCnf::parse(text).boot_target(BootKey::Boot).is_none());
        }
    }
}
