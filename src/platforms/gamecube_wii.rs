use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

use md5::{Digest, Md5};

use crate::stream::MAX_INPUT_BYTES;
use crate::{ErrorKind, GameInfo, HashError, Platform};

const CLUSTER_BYTES: u64 = 0x8000;
const PAYLOAD_BYTES: u64 = 0x7c00;
const BUFFER_BYTES: usize = 64 * 1024;

pub(crate) enum NintendoFormat {
    GameCubeDisc([u8; 6]),
    WiiDisc([u8; 6]),
    WiiWad,
}

pub(crate) fn probe(
    file: &mut File,
    size: u64,
    selected: Option<Platform>,
) -> Result<Option<NintendoFormat>, HashError> {
    let (min_size, max_size, label) = match selected {
        Some(Platform::GameCube) => (0x20, 0x20, "GameCube signature"),
        Some(Platform::Wii) => (8, 0x1c, "Wii signature"),
        None => (8, 0x20, "Nintendo signature"),
        _ => unreachable!("only GameCube and Wii use Nintendo disc signatures"),
    };

    if size < min_size {
        return Ok(None);
    }

    let mut header = [0; 0x20];
    let header = &mut header[..size.min(max_size) as usize];
    seek(file, 0, label)?;
    read(file, header, label)?;

    // Retain ID6 (game and maker), not the disc number or revision.
    let disc_id = || header[..6].try_into().unwrap();

    if selected != Some(Platform::Wii) && header.get(0x1c..0x20) == Some(b"\xc2\x33\x9f\x3d") {
        return Ok(Some(NintendoFormat::GameCubeDisc(disc_id())));
    }

    if selected != Some(Platform::GameCube) {
        if header.get(0x18..0x1c) == Some(b"\x5d\x1c\x9e\xa3") {
            return Ok(Some(NintendoFormat::WiiDisc(disc_id())));
        }

        if &header[4..8] == b"Is\0\0" {
            return Ok(Some(NintendoFormat::WiiWad));
        }
    }

    Ok(None)
}

pub(crate) fn hash(
    file: &mut File,
    size: u64,
    format: NintendoFormat,
    include_metadata: bool,
) -> Result<GameInfo, HashError> {
    let mut hash = NintendoHasher::new(file, size);

    let disc_serial = |id: &[u8; 6]| {
        if include_metadata {
            crate::serial::nintendo_game_code(id)
        } else {
            None
        }
    };

    let (platform, serial) = match format {
        NintendoFormat::GameCubeDisc(id) => {
            hash.nintendo_disc_partition(0, 0)?;
            (Platform::GameCube, disc_serial(&id))
        }
        NintendoFormat::WiiDisc(id) => {
            hash.disc()?;
            (Platform::Wii, disc_serial(&id))
        }
        NintendoFormat::WiiWad => (Platform::Wii, hash.wad(include_metadata)?),
    };

    Ok(platform.info(hex::encode(hash.md5.finalize()), serial))
}

struct NintendoHasher<R> {
    reader: R,
    size: u64,
    md5: Md5,
    buffer: [u8; BUFFER_BYTES],
}

impl<R: Read + Seek> NintendoHasher<R> {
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

    fn wad(&mut self, include_metadata: bool) -> Result<Option<String>, HashError> {
        let cert = self.read_at::<4>(8, "WiiWare certificate length")?;
        let lengths = self.read_at::<8>(0x10, "WiiWare ticket and TMD lengths")?;
        let ticket_length = be32(&lengths, 0);
        let declared_tmd_length = be32(&lengths, 4);

        // The reference stores WAD section addresses and aligned lengths as u32.
        let tmd_offset = 0x40u32
            .wrapping_add(align(u32::from_be_bytes(cert), 64))
            .wrapping_add(align(ticket_length, 64));
        let aligned_tmd_length = align(declared_tmd_length, 64).min(MAX_INPUT_BYTES as u32);

        self.append(
            u64::from(tmd_offset),
            u64::from(aligned_tmd_length),
            "WiiWare TMD",
        )?;

        let (content_count, serial) =
            self.wad_metadata(u64::from(tmd_offset), declared_tmd_length, include_metadata)?;

        let mut address = tmd_offset.wrapping_add(aligned_tmd_length);

        for index in 0..u64::from(content_count) {
            let record = self.read_at::<8>(
                u64::from(tmd_offset) + 0x1ec + 0x24 * index,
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

        Ok(serial)
    }

    fn wad_metadata(
        &mut self,
        tmd_offset: u64,
        declared_length: u32,
        include_serial: bool,
    ) -> Result<(u16, Option<String>), HashError> {
        const TITLE_ID_OFFSET: u64 = 0x18c;
        const CONTENT_COUNT_OFFSET: u64 = 0x1de;

        // The count is mandatory. Alignment padding contributes to the hash,
        // but cannot supply a missing or incomplete eight-byte title ID.
        if !include_serial || u64::from(declared_length) < TITLE_ID_OFFSET + 8 {
            let count =
                self.read_at::<2>(tmd_offset + CONTENT_COUNT_OFFSET, "WiiWare content count")?;

            return Ok((u16::from_be_bytes(count), None));
        }

        // Read both fields in one seek, from the title ID through the count.
        const COUNT_INDEX: usize = (CONTENT_COUNT_OFFSET - TITLE_ID_OFFSET) as usize;
        let fields = self.read_at::<{ COUNT_INDEX + 2 }>(
            tmd_offset + TITLE_ID_OFFSET,
            "WiiWare content count",
        )?;

        let count = u16::from_be_bytes([fields[COUNT_INDEX], fields[COUNT_INDEX + 1]]);
        let title_id = &fields[..8];
        let serial = (title_id != [0; 8] && title_id != [0xff; 8]).then(|| hex::encode(title_id));

        Ok((count, serial))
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
