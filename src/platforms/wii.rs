use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

use md5::{Digest, Md5};

use crate::stream::MAX_INPUT_BYTES;
use crate::{ErrorKind, GameInfo, HashError, Platform};

const CLUSTER_BYTES: u64 = 0x8000;
const PAYLOAD_BYTES: u64 = 0x7c00;
const BUFFER_BYTES: usize = 64 * 1024;

pub(crate) enum WiiFormat {
    Disc,
    Wad,
}

pub(crate) fn probe(file: &mut File, size: u64) -> Result<Option<WiiFormat>, HashError> {
    let mut header = [0; 0x1c];
    let length = size.min(header.len() as u64) as usize;
    let header = &mut header[..length];

    if header.len() < 8 {
        return Ok(None);
    }

    let label = "Wii signature";
    seek(file, 0, label)?;
    read(file, header, label)?;

    Ok(if header.get(0x18..0x1c) == Some(b"\x5d\x1c\x9e\xa3") {
        Some(WiiFormat::Disc)
    } else if &header[4..8] == b"Is\0\0" {
        Some(WiiFormat::Wad)
    } else {
        None
    })
}

pub(crate) fn hash_wii(
    file: &mut File,
    size: u64,
    format: WiiFormat,
) -> Result<GameInfo, HashError> {
    let mut hash = WiiHasher::new(file, size);

    match format {
        WiiFormat::Disc => hash.disc()?,
        WiiFormat::Wad => hash.wad()?,
    }

    Ok(Platform::Wii.info(hex::encode(hash.md5.finalize()), None))
}

struct WiiHasher<R> {
    reader: R,
    size: u64,
    md5: Md5,
    buffer: [u8; BUFFER_BYTES],
}

impl<R: Read + Seek> WiiHasher<R> {
    fn new(reader: R, size: u64) -> Self {
        Self {
            reader,
            size,
            md5: Md5::new(),
            buffer: [0; BUFFER_BYTES],
        }
    }

    fn disc(&mut self) -> Result<(), HashError> {
        let header = self.read_at::<0x80>(0, "Wii disc header")?;
        self.md5.update(header);

        let stored_clusters = header[0x61] == 0;
        let groups = self.read_at::<32>(0x40000, "Wii partition directory")?;

        self.append(0x4e000, 4, "Wii region code")?;

        if groups
            .as_chunks::<8>()
            .0
            .iter()
            .all(|group| be32(group, 0) == 0)
        {
            return Err(HashError::new(
                ErrorKind::MissingContent,
                "Wii disc has no partitions",
            ));
        }

        for group in groups.as_chunks::<8>().0 {
            let count = u64::from(be32(group, 0));

            if count == 0 {
                continue;
            }

            let table = words(be32(group, 4));
            self.check_range(table, count * 8, "Wii partition table")?;

            for index in 0..count {
                let entry = self.read_at::<8>(table + index * 8, "Wii partition entry")?;

                if be32(&entry, 4) != 1 {
                    self.disc_partition(words(be32(&entry, 0)), stored_clusters)?;
                }
            }
        }

        Ok(())
    }

    fn disc_partition(&mut self, base: u64, stored_clusters: bool) -> Result<(), HashError> {
        let tmd = self.read_at::<8>(base + 0x2a4, "Wii partition TMD fields")?;
        let length = u64::from(be32(&tmd, 0)).min(PAYLOAD_BYTES);

        self.append(base + words(be32(&tmd, 4)), length, "Wii partition TMD")?;

        let data = self.read_at::<8>(base + 0x2b8, "Wii partition data fields")?;

        // The reference treats the data pointer as an absolute file address.
        let start = words(be32(&data, 0));

        if stored_clusters {
            let count = (words(be32(&data, 4)) / CLUSTER_BYTES).min(1024);

            for index in 0..count {
                self.append(
                    start + index * CLUSTER_BYTES + 0x400,
                    PAYLOAD_BYTES,
                    "Wii cluster payload",
                )?;
            }

            Ok(())
        } else {
            self.nintendo_disc_partition(start as u32, 2)
        }
    }

    fn nintendo_disc_partition(&mut self, base: u32, shift: u32) -> Result<(), HashError> {
        // rcheevos computes this seek in uint32_t, unlike its 64-bit DOL seeks.
        let lengths = self.read_at::<8>(
            u64::from(base.wrapping_add(0x2454)),
            "Nintendo apploader lengths",
        )?;
        let base = u64::from(base);
        let header_len = 0x2460u32
            .checked_add(be32(&lengths, 0))
            .and_then(|len| len.checked_add(be32(&lengths, 4)))
            .ok_or_else(|| {
                HashError::new(
                    ErrorKind::MalformedMedia,
                    "Nintendo apploader length overflows",
                )
            })?;

        self.append(
            base,
            u64::from(header_len.min(0x100000)),
            "Nintendo partition header",
        )?;

        let pointer = self.read_at::<4>(base + 0x420, "Nintendo boot DOL pointer")?;
        let table = self.read_at::<0xd8>(
            base + (u64::from(u32::from_be_bytes(pointer)) << shift),
            "Nintendo DOL table",
        )?;

        for index in 0..18 {
            let length = u64::from(be32(&table, 0x90 + index * 4)) << shift;
            let offset = u64::from(be32(&table, index * 4)) << shift;

            self.append(base + offset, length, "Nintendo DOL segment")?;
        }

        Ok(())
    }

    fn wad(&mut self) -> Result<(), HashError> {
        let cert = self.read_at::<4>(8, "WiiWare certificate length")?;
        let lengths = self.read_at::<8>(0x10, "WiiWare ticket and TMD lengths")?;

        // The reference stores WAD section addresses and aligned lengths as u32.
        let tmd_length = align(be32(&lengths, 4), 64).min(MAX_INPUT_BYTES as u32);
        let tmd = 0x40u32
            .wrapping_add(align(u32::from_be_bytes(cert), 64))
            .wrapping_add(align(be32(&lengths, 0), 64));

        self.append(u64::from(tmd), u64::from(tmd_length), "WiiWare TMD")?;

        let count = self.read_at::<2>(u64::from(tmd) + 0x1de, "WiiWare content count")?;
        let mut address = tmd.wrapping_add(tmd_length);

        for index in 0..u64::from(u16::from_be_bytes(count)) {
            let record = self.read_at::<8>(
                u64::from(tmd) + 0x1ec + 0x24 * index,
                "WiiWare content length",
            )?;
            let length = if be32(&record, 0) == 0 {
                align(be32(&record, 4), 16)
            } else {
                MAX_INPUT_BYTES as u32
            };

            self.append(
                u64::from(address),
                u64::from(length).min(MAX_INPUT_BYTES),
                "WiiWare content",
            )?;

            address = align(address.wrapping_add(length), 64);
        }

        Ok(())
    }

    fn append(&mut self, offset: u64, mut length: u64, label: &str) -> Result<(), HashError> {
        if length == 0 {
            return Ok(());
        }

        self.check_range(offset, length, label)?;
        seek(&mut self.reader, offset, label)?;

        while length != 0 {
            let count = length.min(BUFFER_BYTES as u64) as usize;
            let chunk = &mut self.buffer[..count];

            read(&mut self.reader, chunk, label)?;
            self.md5.update(&*chunk);
            length -= count as u64;
        }

        Ok(())
    }

    fn read_at<const N: usize>(&mut self, offset: u64, label: &str) -> Result<[u8; N], HashError> {
        self.check_range(offset, N as u64, label)?;
        seek(&mut self.reader, offset, label)?;

        let mut bytes = [0; N];
        read(&mut self.reader, &mut bytes, label)?;

        Ok(bytes)
    }

    fn check_range(&self, offset: u64, length: u64, label: &str) -> Result<(), HashError> {
        let end = offset.checked_add(length).ok_or_else(|| {
            HashError::new(
                ErrorKind::MalformedMedia,
                format!("{label} range overflows"),
            )
        })?;

        if end > self.size {
            return Err(HashError::new(
                ErrorKind::TruncatedContent,
                format!(
                    "{label} ends at {end:#x}, beyond file size {:#x}",
                    self.size
                ),
            ));
        }

        Ok(())
    }
}

fn be32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn words(value: u32) -> u64 {
    u64::from(value) << 2
}

fn align(value: u32, alignment: u32) -> u32 {
    value.wrapping_add(alignment - 1) & !(alignment - 1)
}

fn seek(reader: &mut impl Seek, offset: u64, label: &str) -> Result<(), HashError> {
    reader
        .seek(SeekFrom::Start(offset))
        .map_err(|error| HashError::io(format!("cannot seek to {label} at {offset:#x}"), error))?;

    Ok(())
}

fn read(reader: &mut impl Read, bytes: &mut [u8], label: &str) -> Result<(), HashError> {
    reader
        .read_exact(bytes)
        .map_err(|error| HashError::io(format!("cannot read {label}"), error))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    // Derived from rcheevos test/rhash/data.c (fill_image, generate_gamecube_iso).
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
    fn gamecube_fixture_prefix() -> [u8; 0x4200] {
        let mut image = [0; 0x4200];
        let size = 32u32 * 1024 * 1024;
        let mut remaining = size as usize;
        let mut seed = size ^ (size >> 8) ^ ((size - 1).wrapping_mul(25387));
        let mut pos = 0;

        while pos < image.len() {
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

            let end = (pos + count).min(image.len());
            image[pos..end].fill(value);
            pos = end;
            remaining -= count;
            seed = seed.wrapping_mul(0x41c64e6d).wrapping_add(12345) & 0x7fff_ffff;
        }

        image[0x1c..0x20].copy_from_slice(b"\xc2\x33\x9f\x3d");
        let mut put = |offset: usize, value: u32| {
            image[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
        };

        put(0x2454, 0xff);
        put(0x2458, 0xff);
        put(0x420, 0x3000);

        for index in 0..18 {
            put(0x3000 + index * 4, 0x3100 + 0x100 * index as u32);
            put(0x3090 + index * 4, if index % 2 == 0 { 0xff } else { 0 });
        }

        image
    }

    #[test]
    fn shared_nintendo_partition_matches_upstream_gamecube_vector() {
        let image = gamecube_fixture_prefix();
        let mut hash = WiiHasher::new(Cursor::new(&image), image.len() as u64);
        hash.nintendo_disc_partition(0, 0).unwrap();

        assert_eq!(
            hex::encode(hash.md5.finalize()),
            "c7803b704fa43d22d8f6e55f4789cb45"
        );
    }
}
