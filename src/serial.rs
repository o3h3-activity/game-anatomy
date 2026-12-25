use std::io::{self, Read, Seek, SeekFrom};

use crate::Platform;
use crate::platforms::{arcade, mega_drive, nes, snes};

/// Only SNES headers can fall beyond the first 64 KiB of a streamed cartridge.
pub(crate) fn cartridge_serial(
    platform: Platform,
    chunk: &[u8],
    chunk_start: u64,
    payload_start: u64,
) -> Option<String> {
    match platform {
        Platform::SuperNintendo => snes::serial(chunk, chunk_start, payload_start),
        _ if chunk_start != 0 => None,

        Platform::NintendoEntertainmentSystem => nes::fds_serial(chunk),
        Platform::GameBoyAdvance => nintendo_game_code(chunk.get(0xac..0xb0)?),
        Platform::GameBoy | Platform::GameBoyColor => game_boy_serial(chunk),

        Platform::MegaDrive => mega_drive::serial(chunk),
        Platform::MasterSystem | Platform::GameGear => sega_8bit_serial(chunk),
        Platform::Arcade => arcade::neo_serial(chunk),
        _ => None,
    }
}

/// Nintendo game codes occupy the entire field. An all-zero code is a placeholder.
pub(crate) fn nintendo_game_code(field: &[u8]) -> Option<String> {
    let valid_characters = field
        .iter()
        .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit());

    if !valid_characters || field.iter().all(|&byte| byte == b'0') {
        return None;
    }

    Some(str::from_utf8(field).ok()?.to_owned())
}

fn game_boy_serial(rom: &[u8]) -> Option<String> {
    // Older cartridges can use the entire area through 0x143 for the title.
    let cgb_flag = *rom.get(0x143)?;

    if !matches!(cgb_flag, 0x00 | 0x80 | 0xc0) {
        return None;
    }

    // Without NUL padding after the title, require the new licensee format
    // before treating the last four characters as a separate game code.
    if rom[0x13e] != 0 {
        let licensee = rom.get(0x144..0x146)?;

        if rom.get(0x14b) != Some(&0x33) || !licensee.iter().all(u8::is_ascii_alphanumeric) {
            return None;
        }
    }

    nintendo_game_code(&rom[0x13f..0x143])
}

/// Strip field padding, preserving punctuation, internal spaces and revision text.
pub(crate) fn sega_product_number(field: &[u8]) -> Option<String> {
    let number = str::from_utf8(field).ok()?.trim_matches([' ', '\0']);

    if !number
        .bytes()
        .all(|byte| byte.is_ascii_graphic() || byte == b' ')
    {
        return None;
    }

    let has_identifier = number
        .bytes()
        .any(|byte| byte.is_ascii_alphanumeric() && byte != b'0');

    has_identifier.then(|| number.to_owned())
}

fn sega_8bit_serial(rom: &[u8]) -> Option<String> {
    let header = sega_8bit_header(rom)?;

    // The high nibble is a binary prefix (A means 10), not a decimal digit.
    // The low nibble holds the revision and is not part of the product code.
    let mut number = u32::from(header[14] >> 4);

    // The remaining four digits are packed decimal, least significant pair first.
    for packed_digits in [header[13], header[12]] {
        let tens = packed_digits >> 4;
        let ones = packed_digits & 0x0f;

        if tens > 9 || ones > 9 {
            return None;
        }

        number = number * 100 + u32::from(tens * 10 + ones);
    }

    (number != 0).then(|| format!("{number:04}"))
}

fn sega_8bit_header(rom: &[u8]) -> Option<&[u8]> {
    // Follow the BIOS search order, then retry after a 512-byte copier prefix.
    for prefix_len in [0, 512] {
        for boundary in [32 * 1024, 16 * 1024, 8 * 1024] {
            let end = prefix_len + boundary;

            if let Some(header) = rom.get(end - 16..end)
                && header.starts_with(b"TMR SEGA")
            {
                return Some(header);
            }
        }
    }

    None
}

/// Returns the final boot filename component without interpreting it.
pub(crate) fn console_serial(name: &str) -> Option<String> {
    name.rsplit(['/', '\\']).next().map(str::to_owned)
}

const MAX_SFO_BYTES: u64 = 64 * 1024 * 1024;
const SFO_HEADER_SIZE: usize = 20;
const SFO_ENTRY_SIZE: usize = 16;
const SFO_INDEX_CHUNK_SIZE: usize = 4096;
const SFO_KEY_WINDOW_SIZE: usize = 256;
const SFO_STRING_FORMAT: u16 = 0x0204;
const PBP_HEADER_SIZE: usize = 40;
const DISC_ID_KEY: &[u8] = b"DISC_ID\0";

/// Extracts the raw `DISC_ID` string from a PARAM.SFO reader.
pub(crate) fn sfo_serial(
    length: u64,
    read_at: impl FnMut(u64, &mut [u8]) -> io::Result<()>,
) -> Option<String> {
    let mut reader = SfoReader::new(length, read_at);
    let mut header = [0; SFO_HEADER_SIZE];
    reader.read_exact_at(0, &mut header)?;

    if header.get(..4)? != b"\0PSF" {
        return None;
    }

    let key_table_offset = read_u32(&header, 8)? as u64;
    let value_table_offset = read_u32(&header, 12)? as u64;
    let entry_count = read_u32(&header, 16)? as u64;
    let entries_size = entry_count.checked_mul(SFO_ENTRY_SIZE as u64)?;
    let entries_end = (SFO_HEADER_SIZE as u64).checked_add(entries_size)?;

    if entries_end > length
        || key_table_offset < entries_end
        || value_table_offset < key_table_offset
        || value_table_offset > length
    {
        return None;
    }

    let last_key_nul = reader.last_key_nul(key_table_offset, value_table_offset)?;
    let mut index_chunk = [0; SFO_INDEX_CHUNK_SIZE];
    let mut index_offset = 0;

    while index_offset < entries_size {
        let chunk_length = (entries_size - index_offset)
            .min(SFO_INDEX_CHUNK_SIZE as u64)
            .try_into()
            .ok()?;
        let entry_offset = (SFO_HEADER_SIZE as u64).checked_add(index_offset)?;
        reader.read_exact_at(entry_offset, &mut index_chunk[..chunk_length])?;

        for entry in index_chunk[..chunk_length].as_chunks::<SFO_ENTRY_SIZE>().0 {
            let key_offset = read_u16(entry, 0)? as u64;
            let value_format = read_u16(entry, 2)?;
            let value_length = read_u32(entry, 4)? as u64;
            let value_max_length = read_u32(entry, 8)? as u64;
            let value_offset = read_u32(entry, 12)? as u64;

            let key_start = key_table_offset.checked_add(key_offset)?;

            if key_start > last_key_nul {
                return None;
            }

            if !reader.key_matches_disc_id(key_start, value_table_offset)? {
                continue;
            }

            if value_format != SFO_STRING_FORMAT
                || value_length == 0
                || value_length > value_max_length
            {
                return None;
            }

            let value_start = value_table_offset.checked_add(value_offset)?;
            let value_max_end = value_start.checked_add(value_max_length)?;
            let value_end = value_start.checked_add(value_length)?;

            if value_max_end > length || value_end > value_max_end {
                return None;
            }

            let mut value = vec![0; value_length.try_into().ok()?];
            reader.read_exact_at(value_start, &mut value)?;

            if value.pop()? != 0 {
                return None;
            }

            return String::from_utf8(value).ok();
        }

        index_offset = index_offset.checked_add(chunk_length as u64)?;
    }

    None
}

/// Reads the PARAM.SFO section of a PBP without loading the rest of the
/// container.
pub(crate) fn pbp_serial<R: Read + Seek>(file: &mut R, file_length: u64) -> Option<String> {
    file.rewind().ok()?;

    if file_length < PBP_HEADER_SIZE as u64 {
        return None;
    }

    let mut header = [0; PBP_HEADER_SIZE];
    file.read_exact(&mut header).ok()?;

    if header.get(..4)? != b"\0PBP" {
        return None;
    }

    let mut offsets = [0_u64; 8];

    for (index, offset) in offsets.iter_mut().enumerate() {
        *offset = read_u32(&header, 8 + index * 4)? as u64;
    }

    if offsets[0] < PBP_HEADER_SIZE as u64
        || offsets.iter().any(|&offset| offset > file_length)
        || offsets.windows(2).any(|pair| pair[0] > pair[1])
    {
        return None;
    }

    let param_length = offsets[1].checked_sub(offsets[0])?;

    if param_length > MAX_SFO_BYTES {
        return None;
    }

    sfo_serial(param_length, |offset, buffer| {
        let position = offsets[0]
            .checked_add(offset)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "SFO offset overflow"))?;
        file.seek(SeekFrom::Start(position))?;
        file.read_exact(buffer)
    })
}

struct SfoReader<F> {
    length: u64,
    read_at: F,
    key_window: [u8; SFO_KEY_WINDOW_SIZE],
    key_window_offset: u64,
    key_window_length: usize,
}

impl<F> SfoReader<F>
where
    F: FnMut(u64, &mut [u8]) -> io::Result<()>,
{
    fn new(length: u64, read_at: F) -> Self {
        Self {
            length,
            read_at,
            key_window: [0; SFO_KEY_WINDOW_SIZE],
            key_window_offset: 0,
            key_window_length: 0,
        }
    }

    fn read_exact_at(&mut self, offset: u64, buffer: &mut [u8]) -> Option<()> {
        let end = offset.checked_add(buffer.len() as u64)?;

        if end > self.length {
            return None;
        }

        (self.read_at)(offset, buffer).ok()
    }

    fn last_key_nul(&mut self, key_table_offset: u64, value_table_offset: u64) -> Option<u64> {
        let mut cursor = value_table_offset;
        let mut chunk = [0; SFO_INDEX_CHUNK_SIZE];

        while cursor > key_table_offset {
            let chunk_length = (cursor - key_table_offset)
                .min(SFO_INDEX_CHUNK_SIZE as u64)
                .try_into()
                .ok()?;
            let chunk_offset = cursor.checked_sub(chunk_length as u64)?;
            self.read_exact_at(chunk_offset, &mut chunk[..chunk_length])?;

            if let Some(index) = chunk[..chunk_length].iter().rposition(|&byte| byte == 0) {
                return chunk_offset.checked_add(index as u64);
            }

            cursor = chunk_offset;
        }

        None
    }

    fn key_matches_disc_id(&mut self, key_start: u64, value_table_offset: u64) -> Option<bool> {
        let key_end = key_start.checked_add(DISC_ID_KEY.len() as u64)?;

        if key_end > value_table_offset {
            return Some(false);
        }

        let window_end = self
            .key_window_offset
            .checked_add(self.key_window_length as u64)?;

        if key_start < self.key_window_offset || key_end > window_end {
            let window_length = (value_table_offset - key_start)
                .min(SFO_KEY_WINDOW_SIZE as u64)
                .try_into()
                .ok()?;
            (self.read_at)(key_start, &mut self.key_window[..window_length]).ok()?;
            self.key_window_offset = key_start;
            self.key_window_length = window_length;
        }

        let start: usize = (key_start - self.key_window_offset).try_into().ok()?;
        let end = start.checked_add(DISC_ID_KEY.len())?;

        Some(self.key_window.get(start..end)? == DISC_ID_KEY)
    }
}

fn read_u16(data: &[u8], offset: usize) -> Option<u16> {
    let bytes: [u8; 2] = data.get(offset..offset.checked_add(2)?)?.try_into().ok()?;

    Some(u16::from_le_bytes(bytes))
}

fn read_u32(data: &[u8], offset: usize) -> Option<u32> {
    let bytes: [u8; 4] = data.get(offset..offset.checked_add(4)?)?.try_into().ok()?;

    Some(u32::from_le_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use std::io::{self, Cursor, Read, Seek, SeekFrom};

    use super::{
        MAX_SFO_BYTES, PBP_HEADER_SIZE, SFO_ENTRY_SIZE, SFO_HEADER_SIZE, console_serial,
        pbp_serial, sfo_serial,
    };

    #[test]
    fn console_serial_returns_the_raw_final_path_component() {
        assert_eq!(
            console_serial(r"bOoT\sLuS_000.00"),
            Some("sLuS_000.00".to_owned())
        );
        assert_eq!(console_serial("boot/PSX.EXE"), Some("PSX.EXE".to_owned()));
    }

    #[test]
    fn sfo_serial_preserves_arbitrary_disc_id_text() {
        assert_eq!(
            sfo_serial_from_slice(&sfo_with_disc_id("arbitrary disc id!")),
            Some("arbitrary disc id!".to_owned())
        );
    }

    #[test]
    fn sfo_serial_rejects_bad_offsets_values_and_types() {
        let valid = sfo_with_disc_id("SLUS12345");

        let mut invalid_offset = valid.clone();
        invalid_offset[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(sfo_serial_from_slice(&invalid_offset), None);

        let mut invalid_type = valid.clone();
        invalid_type[22..24].copy_from_slice(&0x0404_u16.to_le_bytes());
        assert_eq!(sfo_serial_from_slice(&invalid_type), None);

        let mut unterminated_value = valid.clone();
        *unterminated_value.last_mut().unwrap() = b'X';
        assert_eq!(sfo_serial_from_slice(&unterminated_value), None);

        let mut truncated_value = valid;
        truncated_value.pop();
        assert_eq!(sfo_serial_from_slice(&truncated_value), None);
    }

    #[test]
    fn sfo_serial_handles_long_reused_key_offsets() {
        let mut key_table = vec![b'X'; 32 * 1024];
        key_table.push(0);
        let disc_id_offset = key_table.len() as u16;
        key_table.extend_from_slice(b"DISC_ID\0");

        let mut entries = vec![(0, 0x0404, 0, 0, 0); 32];
        entries.push((disc_id_offset, 0x0204, 10, 10, 0));
        let sfo = sfo_with_entries(&entries, &key_table, b"SLUS12345\0");

        assert_eq!(sfo_serial_from_slice(&sfo), Some("SLUS12345".to_owned()));
    }

    #[test]
    fn sfo_serial_preserves_malformed_key_and_first_disc_id_precedence() {
        let malformed = sfo_with_entries(
            &[(8, 0x0404, 0, 0, 0), (0, 0x0204, 6, 6, 0)],
            b"DISC_ID\0unterminated",
            b"FIRST\0",
        );
        assert_eq!(sfo_serial_from_slice(&malformed), None);

        let first_disc_id = sfo_with_entries(
            &[(0, 0x0204, 6, 6, 0), (8, 0x0204, 7, 7, 6)],
            b"DISC_ID\0DISC_ID\0",
            b"FIRST\0SECOND\0",
        );
        assert_eq!(
            sfo_serial_from_slice(&first_disc_id),
            Some("FIRST".to_owned())
        );
    }

    #[test]
    fn pbp_serial_reads_the_param_sfo_section() {
        let sfo = sfo_with_disc_id("raw/PBP id");
        let bytes = pbp_with_offsets(&sfo, None);
        let size = bytes.len() as u64;

        assert_eq!(
            pbp_serial(&mut Cursor::new(bytes), size),
            Some("raw/PBP id".to_owned())
        );
    }

    #[test]
    fn pbp_serial_reads_only_relevant_metadata_at_sfo_cap() {
        let param_start = PBP_HEADER_SIZE as u64;
        let key_table_offset = MAX_SFO_BYTES - 11;
        let value_table_offset = MAX_SFO_BYTES - 3;
        let sfo_header = sfo_header(
            key_table_offset as u32,
            value_table_offset as u32,
            &[(0, 0x0204, 3, 3, 0)],
        );
        let pbp_header = pbp_header(param_start, param_start + MAX_SFO_BYTES);
        let file_length = param_start + MAX_SFO_BYTES;
        let mut reader = SparseReader::new(file_length);
        reader.add_range(0, &pbp_header);
        reader.add_range(param_start, &sfo_header);
        reader.add_range(param_start + key_table_offset, b"DISC_ID\0");
        reader.add_range(param_start + value_table_offset, b"ID\0");

        assert_eq!(pbp_serial(&mut reader, file_length), Some("ID".to_owned()));
        assert!(
            reader.bytes_read < 8 * 1024,
            "serial extraction read {} bytes",
            reader.bytes_read
        );
    }

    #[test]
    fn pbp_serial_rejects_param_sfo_over_cap() {
        let param_start = PBP_HEADER_SIZE as u64;
        let param_length = MAX_SFO_BYTES + 1;
        let key_table_offset = param_length - 11;
        let value_table_offset = param_length - 3;
        let sfo_header = sfo_header(
            key_table_offset as u32,
            value_table_offset as u32,
            &[(0, 0x0204, 3, 3, 0)],
        );
        let file_length = param_start + param_length;
        let mut reader = SparseReader::new(file_length);
        reader.add_range(0, &pbp_header(param_start, file_length));
        reader.add_range(param_start, &sfo_header);
        reader.add_range(param_start + key_table_offset, b"DISC_ID\0");
        reader.add_range(param_start + value_table_offset, b"ID\0");

        assert_eq!(pbp_serial(&mut reader, file_length), None);
    }

    #[test]
    fn pbp_serial_rejects_nonmonotonic_section_offsets() {
        let sfo = sfo_with_disc_id("SLUS12345");
        let bytes = pbp_with_offsets(&sfo, Some([40, 39, 40, 40, 40, 40, 40, 40]));
        let size = bytes.len() as u64;
        let serial = pbp_serial(&mut Cursor::new(bytes), size);

        assert_eq!(serial, None);
    }

    fn sfo_serial_from_slice(data: &[u8]) -> Option<String> {
        sfo_serial(data.len() as u64, |offset, buffer| {
            let start = usize::try_from(offset).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "SFO offset does not fit")
            })?;
            let end = start.checked_add(buffer.len()).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "SFO range overflows")
            })?;
            buffer.copy_from_slice(data.get(start..end).ok_or_else(|| {
                io::Error::new(io::ErrorKind::UnexpectedEof, "SFO range is unavailable")
            })?);
            Ok(())
        })
    }

    fn sfo_with_disc_id(disc_id: &str) -> Vec<u8> {
        let value_length = disc_id.len() as u32 + 1;
        sfo_with_entries(
            &[(0, 0x0204, value_length, value_length, 0)],
            b"DISC_ID\0",
            &[disc_id.as_bytes(), &[0]].concat(),
        )
    }

    fn sfo_with_entries(
        entries: &[(u16, u16, u32, u32, u32)],
        key_table: &[u8],
        value_table: &[u8],
    ) -> Vec<u8> {
        let key_table_offset = SFO_HEADER_SIZE + entries.len() * SFO_ENTRY_SIZE;
        let value_table_offset = key_table_offset + key_table.len();
        let mut sfo = sfo_header(key_table_offset as u32, value_table_offset as u32, entries);
        sfo.extend_from_slice(key_table);
        sfo.extend_from_slice(value_table);
        sfo
    }

    fn sfo_header(
        key_table_offset: u32,
        value_table_offset: u32,
        entries: &[(u16, u16, u32, u32, u32)],
    ) -> Vec<u8> {
        let mut sfo = Vec::with_capacity(SFO_HEADER_SIZE + entries.len() * SFO_ENTRY_SIZE);
        sfo.extend_from_slice(b"\0PSF");
        sfo.extend_from_slice(&0x0000_0101_u32.to_le_bytes());
        sfo.extend_from_slice(&key_table_offset.to_le_bytes());
        sfo.extend_from_slice(&value_table_offset.to_le_bytes());
        sfo.extend_from_slice(&(entries.len() as u32).to_le_bytes());

        for &(key_offset, value_format, value_length, value_max_length, value_offset) in entries {
            sfo.extend_from_slice(&key_offset.to_le_bytes());
            sfo.extend_from_slice(&value_format.to_le_bytes());
            sfo.extend_from_slice(&value_length.to_le_bytes());
            sfo.extend_from_slice(&value_max_length.to_le_bytes());
            sfo.extend_from_slice(&value_offset.to_le_bytes());
        }

        sfo
    }

    fn pbp_with_offsets(sfo: &[u8], offsets: Option<[u32; 8]>) -> Vec<u8> {
        let sfo_end = PBP_HEADER_SIZE as u32 + sfo.len() as u32;
        let offsets = offsets.unwrap_or([
            sfo_end - sfo.len() as u32,
            sfo_end,
            sfo_end,
            sfo_end,
            sfo_end,
            sfo_end,
            sfo_end,
            sfo_end,
        ]);
        let mut pbp = Vec::with_capacity(PBP_HEADER_SIZE + sfo.len());
        pbp.extend_from_slice(b"\0PBP");
        pbp.extend_from_slice(&0x0001_0000_u32.to_le_bytes());

        for offset in offsets {
            pbp.extend_from_slice(&offset.to_le_bytes());
        }

        pbp.extend_from_slice(sfo);

        pbp
    }

    fn pbp_header(param_start: u64, param_end: u64) -> Vec<u8> {
        let mut pbp = Vec::with_capacity(PBP_HEADER_SIZE);
        pbp.extend_from_slice(b"\0PBP");
        pbp.extend_from_slice(&0x0001_0000_u32.to_le_bytes());

        for offset in [
            param_start,
            param_end,
            param_end,
            param_end,
            param_end,
            param_end,
            param_end,
            param_end,
        ] {
            pbp.extend_from_slice(&(offset as u32).to_le_bytes());
        }

        pbp
    }

    struct SparseReader {
        length: u64,
        position: u64,
        bytes_read: usize,
        ranges: Vec<(u64, Vec<u8>)>,
    }

    impl SparseReader {
        fn new(length: u64) -> Self {
            Self {
                length,
                position: 0,
                bytes_read: 0,
                ranges: Vec::new(),
            }
        }

        fn add_range(&mut self, offset: u64, data: &[u8]) {
            self.ranges.push((offset, data.to_vec()));
        }
    }

    impl Read for SparseReader {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let length = self
                .length
                .saturating_sub(self.position)
                .min(buffer.len() as u64) as usize;

            if length == 0 {
                return Ok(0);
            }

            buffer[..length].fill(0);
            let end = self.position + length as u64;
            for (range_offset, range) in &self.ranges {
                let range_end = *range_offset + range.len() as u64;
                let overlap_start = self.position.max(*range_offset);
                let overlap_end = end.min(range_end);

                if overlap_start < overlap_end {
                    let output_start = (overlap_start - self.position) as usize;
                    let source_start = (overlap_start - *range_offset) as usize;
                    let overlap_length = (overlap_end - overlap_start) as usize;
                    buffer[output_start..output_start + overlap_length]
                        .copy_from_slice(&range[source_start..source_start + overlap_length]);
                }
            }

            self.position = end;
            self.bytes_read += length;
            Ok(length)
        }
    }

    impl Seek for SparseReader {
        fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
            let position = match position {
                SeekFrom::Start(offset) => offset as i128,
                SeekFrom::End(offset) => self.length as i128 + offset as i128,
                SeekFrom::Current(offset) => self.position as i128 + offset as i128,
            };

            if !(0..=u64::MAX as i128).contains(&position) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "seek position is invalid",
                ));
            }

            self.position = position as u64;
            Ok(self.position)
        }
    }
}
