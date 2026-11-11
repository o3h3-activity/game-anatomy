//! Bounded ISO 9660 file lookup over any 2048-byte sector source.
//!
//! Directory reads are cached per request and share one metadata budget
//! (depth, cumulative bytes, record count, and non-overlapping sector ranges),
//! so hostile images cannot force unbounded work. Multi-extent and
//! interleaved files are supported.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::io;
use std::sync::Arc;

/// Categories of ISO 9660 parsing and storage failures.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorKind {
    Io,
    Malformed,
    Unsupported,
    Truncated,
    LimitExceeded,
}

/// An ISO 9660 parsing or storage failure.
#[derive(Clone, Debug)]
pub struct Error {
    kind: ErrorKind,
    message: String,
    source: Option<Arc<io::Error>>,
}

impl Error {
    fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            source: None,
        }
    }

    fn io(context: impl Into<String>, source: io::Error) -> Self {
        let kind = match source.kind() {
            io::ErrorKind::UnexpectedEof => ErrorKind::Truncated,
            io::ErrorKind::InvalidData => ErrorKind::Malformed,
            io::ErrorKind::FileTooLarge => ErrorKind::LimitExceeded,
            _ => ErrorKind::Io,
        };

        Self {
            kind,
            message: context.into(),
            source: Some(Arc::new(source)),
        }
    }

    /// Return the category of this failure.
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source.as_deref().map(|source| source as _)
    }
}

/// Logical ISO 9660 sector size in bytes.
pub const ISO_SECTOR: usize = 2048;

/// Random-access storage addressed by 2048-byte logical sectors.
pub trait SectorSource {
    /// Read one logical sector.
    ///
    /// # Errors
    ///
    /// Returns an error if the sector is out of range or unreadable.
    fn read_lba(&mut self, lba: u64) -> io::Result<[u8; ISO_SECTOR]>;

    /// Feed `size` bytes of consecutive sectors starting at `lba` to `feed`,
    /// returning the number of bytes streamed.
    ///
    /// # Errors
    ///
    /// Returns an error if any sector of the extent is out of range or unreadable.
    fn stream_extent<F>(&mut self, lba: u64, size: u64, feed: F) -> io::Result<u64>
    where
        F: FnMut(&[u8]);
}

const MAX_BUFFERED_EXTENT: u64 = 64 << 20;
const MAX_DIRECTORY_DEPTH: usize = 8;
const MAX_DIRECTORY_BYTES: u64 = 128 << 20;
const MAX_PARSED_DIRECTORY_RECORDS: usize = 65_536;

fn le32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

/// Read the first primary volume descriptor's root directory. The descriptor
/// set is consumed through its terminator (or first non-descriptor sector) so
/// malformed primary descriptors are not hidden by an earlier valid one.
///
/// Returns `Ok(None)` when descriptors exist but none is primary.
///
/// # Errors
///
/// Returns an error when sector 16 holds no descriptor, a descriptor is
/// unreadable, or the primary root directory record is malformed.
pub fn read_root<S: SectorSource>(disc: &mut S) -> Result<Option<DirEntry>, Error> {
    let mut root = None;
    let mut found_descriptor = false;

    for lba in 16..80 {
        let sector = disc
            .read_lba(lba)
            .map_err(|error| Error::io(format!("read VD @{lba}"), error))?;

        if &sector[1..6] != b"CD001" {
            break;
        }

        found_descriptor = true;

        match sector[0] {
            1 => {
                let parsed = parse_primary_root(&sector)?;

                if root.is_none() {
                    root = Some(parsed);
                }
            }

            255 => break,
            _ => {}
        }
    }

    if !found_descriptor {
        return Err(Error::new(
            ErrorKind::Unsupported,
            "no ISO 9660 volume descriptors found at sector 16",
        ));
    }

    Ok(root)
}

fn parse_primary_root(sector: &[u8; ISO_SECTOR]) -> Result<DirEntry, Error> {
    let root_len = usize::from(sector[156]);

    if root_len != 34 {
        return Err(Error::new(
            ErrorKind::Malformed,
            format!("PVD root directory record has length {root_len}, expected 34"),
        ));
    }

    parse_dir_record(&sector[156..156 + root_len])
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct FileExtent {
    /// Byte offset of this extent in the entry's logical data, before
    /// clamping to the declared entry size.
    logical_start: u64,
    lba: u32,
    size: u32,
    file_unit_size: u8,
    interleave_gap: u8,
}

/// A directory record, with multi-extent files merged into one entry.
#[derive(Clone)]
pub struct DirEntry {
    pub name: String,
    pub size: u64,
    extents: Vec<FileExtent>,
    flags: u8,
}

impl DirEntry {
    fn is_dir(&self) -> bool {
        self.flags & 0x02 != 0
    }

    fn is_associated(&self) -> bool {
        self.flags & 0x04 != 0
    }

    fn is_real_file(&self) -> bool {
        self.name != "." && self.name != ".."
    }

    /// Stream the first `size` bytes of this entry's data to `feed`.
    ///
    /// Multi-extent data is concatenated in logical order, skipping each
    /// extent's interleave gaps independently.
    ///
    /// # Errors
    ///
    /// Returns an error if `size` exceeds the declared size, the extents are
    /// malformed, or the underlying sectors are unavailable.
    pub fn stream<S, F>(&self, disc: &mut S, size: u64, mut feed: F) -> io::Result<u64>
    where
        S: SectorSource,
        F: FnMut(&[u8]),
    {
        for_each_entry_chunk(self, 0, size, |_, lba, chunk_size| {
            disc.stream_extent(lba, chunk_size, |bytes| feed(bytes))?;
            Ok(())
        })?;

        Ok(size)
    }

    /// Buffer the first `size` bytes of this entry's data.
    ///
    /// # Errors
    ///
    /// As [`DirEntry::stream`]; also refuses buffers larger than 64 MiB.
    pub fn read<S: SectorSource>(&self, disc: &mut S, size: u64) -> io::Result<Vec<u8>> {
        if size > MAX_BUFFERED_EXTENT {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                format!("refusing to buffer a {size}-byte ISO extent"),
            ));
        }

        let mut bytes = Vec::with_capacity(size as usize);
        self.stream(disc, size, |chunk| bytes.extend_from_slice(chunk))?;

        Ok(bytes)
    }

    /// Read the whole first logical sector of this entry's data, including
    /// bytes past its declared size, as rcheevos does for boot metadata.
    ///
    /// # Errors
    ///
    /// Returns an error if the entry has no extent or the sector is unavailable.
    pub fn first_sector<S: SectorSource>(&self, disc: &mut S) -> io::Result<[u8; ISO_SECTOR]> {
        let extent = self.extents.first().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} has no data extent", self.name),
            )
        })?;

        disc.read_lba(u64::from(extent.lba))
    }
}

fn for_each_entry_chunk<F>(entry: &DirEntry, offset: u64, size: u64, mut visit: F) -> io::Result<()>
where
    F: FnMut(u64, u64, u64) -> io::Result<()>,
{
    let requested_end = offset.checked_add(size).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!("{} requested range overflows", entry.name),
        )
    })?;
    if requested_end > entry.size {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!(
                "{} declares {} bytes but {requested_end} bytes were requested",
                entry.name, entry.size
            ),
        ));
    }
    if size == 0 {
        return Ok(());
    }

    // Extent ends never decrease, so binary search skips extents that end
    // before `offset` without rescanning them on every ranged read.
    let first = entry
        .extents
        .partition_point(|extent| extent.logical_start + u64::from(extent.size) <= offset);
    let mut logical_offset = entry
        .extents
        .get(first)
        .map_or_else(
            || {
                entry
                    .extents
                    .last()
                    .map_or(0, |extent| extent.logical_start + u64::from(extent.size))
            },
            |extent| extent.logical_start,
        )
        .min(entry.size);

    for extent in &entry.extents[first..] {
        if logical_offset >= requested_end {
            break;
        }

        let extent_size = (entry.size - logical_offset).min(u64::from(extent.size));
        let extent_end = logical_offset.checked_add(extent_size).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} logical extent offset overflows", entry.name),
            )
        })?;

        if extent_size != 0 && extent_end > offset {
            let lba = u64::from(extent.lba);
            if extent.file_unit_size == 0 {
                if extent.interleave_gap != 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("{} has an interleave gap without a file unit", entry.name),
                    ));
                }

                visit(
                    logical_offset,
                    lba,
                    extent_size.min(requested_end - logical_offset),
                )?;
            } else if extent.interleave_gap == 0 {
                visit(
                    logical_offset,
                    lba,
                    extent_size.min(requested_end - logical_offset),
                )?;
            } else {
                let unit_bytes = u64::from(extent.file_unit_size) * ISO_SECTOR as u64;
                let first_unit = offset.saturating_sub(logical_offset) / unit_bytes;
                let last_unit = (requested_end.min(extent_end) - 1 - logical_offset) / unit_bytes;
                let unit_stride = u64::from(extent.file_unit_size)
                    .checked_add(u64::from(extent.interleave_gap))
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("{} interleaved extent overflows", entry.name),
                        )
                    })?;

                for unit_index in first_unit..=last_unit {
                    let unit_offset = unit_index.checked_mul(unit_bytes).ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("{} logical extent offset overflows", entry.name),
                        )
                    })?;
                    let unit_size = (extent_size - unit_offset).min(unit_bytes);
                    let unit_lba = unit_index
                        .checked_mul(unit_stride)
                        .and_then(|delta| lba.checked_add(delta))
                        .ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::InvalidData,
                                format!("{} interleaved extent overflows", entry.name),
                            )
                        })?;
                    visit(
                        logical_offset + unit_offset,
                        unit_lba,
                        unit_size.min(requested_end - logical_offset - unit_offset),
                    )?;
                }
            }
        }

        logical_offset = extent_end;
    }

    if logical_offset < requested_end {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!(
                "{} is missing {} declared bytes",
                entry.name,
                requested_end - logical_offset
            ),
        ));
    }

    Ok(())
}

fn parse_dir_record(record: &[u8]) -> Result<DirEntry, Error> {
    if record.len() < 33 {
        return Err(Error::new(
            ErrorKind::Malformed,
            format!("directory record too short ({} bytes)", record.len()),
        ));
    }

    let name_len = usize::from(record[32]);

    if 33 + name_len > record.len() {
        return Err(Error::new(
            ErrorKind::Malformed,
            "directory record name overruns record",
        ));
    }

    let name = match name_len {
        0 => String::new(),
        1 if record[33] == 0x00 => String::from("."),
        1 if record[33] == 0x01 => String::from(".."),
        _ => String::from_utf8_lossy(&record[33..33 + name_len]).to_string(),
    };

    let extent_lba = le32(&record[2..6]);
    let lba = extent_lba
        .checked_add(u32::from(record[1]))
        .ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                format!("extended-attribute LBA overflow for {name}"),
            )
        })?;
    let extent_size = le32(&record[10..14]);

    Ok(DirEntry {
        name,
        size: u64::from(extent_size),
        extents: vec![FileExtent {
            logical_start: 0,
            lba,
            size: extent_size,
            file_unit_size: record[26],
            interleave_gap: record[27],
        }],
        flags: record[25],
    })
}

fn read_dir_extent<S: SectorSource>(
    disc: &mut S,
    directory: &DirEntry,
    parsed_records: &mut usize,
) -> Result<Vec<DirEntry>, Error> {
    let mut parser = DirectoryParser::new(parsed_records);
    directory
        .stream(disc, directory.size, |bytes| parser.feed(bytes))
        .map_err(|error| Error::io(format!("read directory {}", directory.name), error))?;
    parser.finish()
}

struct DirectoryParser<'a> {
    parsed_records: &'a mut usize,
    entries: Vec<DirEntry>,
    sector: [u8; ISO_SECTOR],
    sector_len: usize,
    offset: usize,
    error: Option<Error>,
}

impl<'a> DirectoryParser<'a> {
    fn new(parsed_records: &'a mut usize) -> Self {
        Self {
            parsed_records,
            entries: Vec::new(),
            sector: [0; ISO_SECTOR],
            sector_len: 0,
            offset: 0,
            error: None,
        }
    }

    fn feed(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() && self.error.is_none() {
            if self.sector_len == 0 && bytes.len() >= ISO_SECTOR {
                self.error = Self::process_sector(
                    &bytes[..ISO_SECTOR],
                    self.offset,
                    self.parsed_records,
                    &mut self.entries,
                )
                .err();
                self.offset += ISO_SECTOR;
                bytes = &bytes[ISO_SECTOR..];
                continue;
            }

            let take = (ISO_SECTOR - self.sector_len).min(bytes.len());
            self.sector[self.sector_len..self.sector_len + take].copy_from_slice(&bytes[..take]);
            self.sector_len += take;
            bytes = &bytes[take..];

            if self.sector_len == ISO_SECTOR {
                self.error = Self::process_sector(
                    &self.sector,
                    self.offset,
                    self.parsed_records,
                    &mut self.entries,
                )
                .err();
                self.offset += ISO_SECTOR;
                self.sector_len = 0;
            }
        }
    }

    fn finish(mut self) -> Result<Vec<DirEntry>, Error> {
        if self.error.is_none() && self.sector_len != 0 {
            self.error = Self::process_sector(
                &self.sector[..self.sector_len],
                self.offset,
                self.parsed_records,
                &mut self.entries,
            )
            .err();
        }

        if let Some(error) = self.error {
            return Err(error);
        }

        if self
            .entries
            .last()
            .is_some_and(|entry| entry.flags & 0x80 != 0)
        {
            return Err(Error::new(
                ErrorKind::Malformed,
                format!(
                    "multi-extent file {} ends without a final extent",
                    self.entries.last().expect("last entry exists").name
                ),
            ));
        }

        Ok(self.entries)
    }

    fn process_sector(
        sector: &[u8],
        base: usize,
        parsed_records: &mut usize,
        entries: &mut Vec<DirEntry>,
    ) -> Result<(), Error> {
        let mut position = 0;

        while position < sector.len() {
            let len = usize::from(sector[position]);

            if len == 0 {
                break;
            }

            if position + len > ISO_SECTOR || position + len > sector.len() {
                return Err(Error::new(
                    ErrorKind::Malformed,
                    format!(
                        "malformed directory record @offset {} (len {len})",
                        base + position
                    ),
                ));
            }

            if *parsed_records >= MAX_PARSED_DIRECTORY_RECORDS {
                return Err(Error::new(
                    ErrorKind::LimitExceeded,
                    format!("ISO directory records exceed {MAX_PARSED_DIRECTORY_RECORDS}"),
                ));
            }

            *parsed_records += 1;
            let entry = parse_dir_record(&sector[position..position + len])?;

            if let Some(last) = entries.last_mut()
                && last.flags & 0x80 != 0
            {
                if last.name != entry.name {
                    return Err(Error::new(
                        ErrorKind::Malformed,
                        format!("multi-extent file {} is missing its next extent", last.name),
                    ));
                }

                let logical_start = last.size;
                last.size = last.size.checked_add(entry.size).ok_or_else(|| {
                    Error::new(
                        ErrorKind::Malformed,
                        format!("multi-extent size overflow for {}", entry.name),
                    )
                })?;
                last.extents.extend(
                    entry
                        .extents
                        .into_iter()
                        .map(|extent| FileExtent {
                            logical_start,
                            ..extent
                        }),
                );
                last.flags = entry.flags;
            } else {
                entries.push(entry);
            }

            position += len;
        }

        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct DirectoryKey {
    size: u64,
    extents: Vec<FileExtent>,
}

impl From<&DirEntry> for DirectoryKey {
    fn from(entry: &DirEntry) -> Self {
        Self {
            size: entry.size,
            extents: entry.extents.clone(),
        }
    }
}

#[derive(Default)]
struct DirectoryBudget {
    directory_bytes: u64,
    parsed_records: usize,
    physical_ranges: BTreeMap<u64, u64>,
}

impl DirectoryBudget {
    fn consume_directory(&mut self, entry: &DirEntry) -> Result<(), Error> {
        if entry.size > MAX_BUFFERED_EXTENT {
            return Err(Error::new(
                ErrorKind::LimitExceeded,
                format!("ISO directory bytes exceed {MAX_BUFFERED_EXTENT}"),
            ));
        }

        let candidate_bytes = self
            .directory_bytes
            .checked_add(entry.size)
            .ok_or_else(|| {
                Error::new(
                    ErrorKind::LimitExceeded,
                    "ISO cumulative directory size overflows",
                )
            })?;

        if candidate_bytes > MAX_DIRECTORY_BYTES {
            return Err(Error::new(
                ErrorKind::LimitExceeded,
                format!("ISO cumulative directory bytes exceed {MAX_DIRECTORY_BYTES}"),
            ));
        }

        let ranges = directory_physical_ranges(entry)?;

        for (start, end) in &ranges {
            if self
                .physical_ranges
                .range(..=*start)
                .next_back()
                .is_some_and(|(_, previous_end)| *previous_end > *start)
                || self
                    .physical_ranges
                    .range(*start..)
                    .next()
                    .is_some_and(|(next_start, _)| *next_start < *end)
            {
                return Err(Error::new(
                    ErrorKind::Malformed,
                    format!(
                        "directory {} overlaps a previously declared directory sector range {start}..{end}",
                        entry.name
                    ),
                ));
            }
        }

        self.directory_bytes = candidate_bytes;
        for (start, end) in ranges {
            self.physical_ranges.insert(start, end);
        }

        Ok(())
    }
}

fn directory_physical_ranges(entry: &DirEntry) -> Result<Vec<(u64, u64)>, Error> {
    let mut ranges = Vec::new();
    for_each_entry_chunk(entry, 0, entry.size, |_, lba, size| {
        push_sector_range(&mut ranges, lba, size.div_ceil(ISO_SECTOR as u64))
    })
    .map_err(|error| Error::new(ErrorKind::Malformed, error.to_string()))?;

    ranges.sort_unstable_by_key(|(start, _)| *start);
    let mut retained = 0;
    for index in 0..ranges.len() {
        let (start, end) = ranges[index];
        if retained == 0 {
            ranges[retained] = (start, end);
            retained += 1;
            continue;
        }

        let (_, previous_end) = ranges[retained - 1];
        if start < previous_end {
            return Err(Error::new(
                ErrorKind::Malformed,
                format!(
                    "directory {} overlaps its own declared sector ranges {start}..{end}",
                    entry.name
                ),
            ));
        }
        if start == previous_end {
            ranges[retained - 1].1 = end;
        } else {
            ranges[retained] = (start, end);
            retained += 1;
        }
    }
    ranges.truncate(retained);

    Ok(ranges)
}

fn push_sector_range(ranges: &mut Vec<(u64, u64)>, start: u64, sectors: u64) -> io::Result<()> {
    if sectors == 0 {
        return Ok(());
    }

    let end = start.checked_add(sectors).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "directory sector range overflows",
        )
    })?;

    if let Some((_, previous_end)) = ranges.last_mut()
        && *previous_end == start
    {
        *previous_end = end;
    } else {
        ranges.push((start, end));
    }

    Ok(())
}

/// A request-scoped, cache-backed ISO lookup with one shared metadata budget.
pub struct TargetedIso<'a, S> {
    disc: &'a mut S,
    root: DirEntry,
    directories: HashMap<DirectoryKey, Result<Vec<DirEntry>, Error>>,
    budget: DirectoryBudget,
}

impl<'a, S: SectorSource> TargetedIso<'a, S> {
    pub fn new(disc: &'a mut S, root: DirEntry) -> Self {
        Self {
            disc,
            root,
            directories: HashMap::new(),
            budget: DirectoryBudget::default(),
        }
    }

    /// Resolve a `/`- or `\`-separated path case-insensitively; a component
    /// without `;` ignores the entry's version suffix. Directories and
    /// associated files never match the final component.
    ///
    /// # Errors
    ///
    /// Returns an error for malformed directories or an exceeded metadata budget.
    pub fn find_file(&mut self, wanted: &str) -> Result<Option<DirEntry>, Error> {
        let components: Vec<_> = wanted
            .trim_start_matches(['/', '\\'])
            .split(['/', '\\'])
            .filter(|component| !component.is_empty())
            .collect();

        if components.is_empty() {
            return Ok(None);
        }

        let mut current = self.root.clone();

        for (index, component) in components.iter().enumerate() {
            if index >= MAX_DIRECTORY_DEPTH {
                return Err(Error::new(
                    ErrorKind::LimitExceeded,
                    format!(
                        "ISO directory depth exceeds {MAX_DIRECTORY_DEPTH} levels while resolving {wanted}"
                    ),
                ));
            }

            let final_component = index + 1 == components.len();

            let candidate = self
                .read_directory(&current)?
                .iter()
                .find(|entry| {
                    entry.is_real_file()
                        && !entry.is_associated()
                        && component_matches(&entry.name, component)
                        && entry.is_dir() != final_component
                })
                .cloned();

            let Some(candidate) = candidate else {
                return Ok(None);
            };

            if final_component {
                return Ok(Some(candidate));
            }

            current = candidate;
        }

        Ok(None)
    }

    /// Buffer the first `size` bytes of `entry`; see [`DirEntry::read`].
    ///
    /// # Errors
    ///
    /// As [`DirEntry::read`].
    pub fn read_entry(&mut self, entry: &DirEntry, size: u64) -> io::Result<Vec<u8>> {
        entry.read(self.disc, size)
    }

    /// Read logical entry bytes beginning at `offset` into `buffer`.
    ///
    /// # Errors
    ///
    /// Returns [`io::ErrorKind::UnexpectedEof`] when the requested range is
    /// outside the entry or cannot be supplied by its extents.
    pub fn read_entry_at(
        &mut self,
        entry: &DirEntry,
        offset: u64,
        buffer: &mut [u8],
    ) -> io::Result<()> {
        let size = buffer.len() as u64;
        let end = offset.checked_add(size).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("{} requested range overflows", entry.name),
            )
        })?;
        if end > entry.size {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!(
                    "{} declares {} bytes but {} bytes were requested",
                    entry.name, entry.size, end
                ),
            ));
        }

        let mut written = 0;
        for_each_entry_chunk(entry, offset, size, |chunk_offset, lba, chunk_size| {
            let chunk_end = chunk_offset.checked_add(chunk_size).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "ISO entry chunk overflows")
            })?;
            let read_start = chunk_offset.max(offset);
            let read_end = chunk_end.min(end);
            if read_start == read_end {
                return Ok(());
            }

            let source_offset = read_start - chunk_offset;
            let read_size = usize::try_from(read_end - read_start).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "ISO entry chunk is too large")
            })?;
            read_entry_chunk(
                self.disc,
                lba,
                source_offset,
                &mut buffer[written..written + read_size],
            )?;
            written += read_size;
            Ok(())
        })?;

        if written != buffer.len() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("{} is missing requested entry bytes", entry.name),
            ));
        }

        Ok(())
    }

    /// Stream the first `size` bytes of `entry`; see [`DirEntry::stream`].
    ///
    /// # Errors
    ///
    /// As [`DirEntry::stream`].
    pub fn stream_entry<F>(&mut self, entry: &DirEntry, size: u64, feed: F) -> io::Result<u64>
    where
        F: FnMut(&[u8]),
    {
        entry.stream(self.disc, size, feed)
    }

    /// Read the first sector of `entry`; see [`DirEntry::first_sector`].
    ///
    /// # Errors
    ///
    /// As [`DirEntry::first_sector`].
    pub fn read_first_sector(&mut self, entry: &DirEntry) -> io::Result<[u8; ISO_SECTOR]> {
        entry.first_sector(self.disc)
    }

    fn read_directory(&mut self, entry: &DirEntry) -> Result<&[DirEntry], Error> {
        let budget = &mut self.budget;
        let disc = &mut *self.disc;
        let cached = self
            .directories
            .entry(DirectoryKey::from(entry))
            .or_insert_with(|| {
                budget
                    .consume_directory(entry)
                    .and_then(|()| read_dir_extent(disc, entry, &mut budget.parsed_records))
            });

        match cached {
            Ok(entries) => Ok(entries),
            Err(error) => Err(error.clone()),
        }
    }
}

fn read_entry_chunk<S: SectorSource>(
    disc: &mut S,
    lba: u64,
    offset: u64,
    buffer: &mut [u8],
) -> io::Result<()> {
    if buffer.is_empty() {
        return Ok(());
    }

    let sector_offset = (offset % ISO_SECTOR as u64) as usize;
    let mut lba = lba
        .checked_add(offset / ISO_SECTOR as u64)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "ISO entry LBA overflows"))?;
    let mut written = 0;

    if sector_offset != 0 {
        let sector = disc.read_lba(lba)?;
        let take = (ISO_SECTOR - sector_offset).min(buffer.len());
        buffer[..take].copy_from_slice(&sector[sector_offset..sector_offset + take]);
        written = take;
        lba = lba
            .checked_add(1)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "ISO entry LBA overflows"))?;
    }

    if written == buffer.len() {
        return Ok(());
    }

    let expected = (buffer.len() - written) as u64;
    let mut streamed = 0;
    let reported = disc.stream_extent(lba, expected, |bytes| {
        let take = (buffer.len() - written - streamed).min(bytes.len());
        buffer[written + streamed..written + streamed + take].copy_from_slice(&bytes[..take]);
        streamed += take;
    })?;

    if reported != expected || streamed != expected as usize {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "ISO extent ended before the requested entry range",
        ));
    }

    Ok(())
}

fn component_matches(entry_name: &str, wanted: &str) -> bool {
    let entry_name = if wanted.contains(';') {
        entry_name
    } else {
        entry_name.split(';').next().unwrap_or(entry_name)
    };

    entry_name.eq_ignore_ascii_case(wanted)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TruncatedSource;

    impl SectorSource for TruncatedSource {
        fn read_lba(&mut self, _: u64) -> io::Result<[u8; ISO_SECTOR]> {
            Err(io::Error::new(io::ErrorKind::UnexpectedEof, "short image"))
        }

        fn stream_extent<F>(&mut self, _: u64, _: u64, _: F) -> io::Result<u64>
        where
            F: FnMut(&[u8]),
        {
            Err(io::Error::new(io::ErrorKind::UnexpectedEof, "short image"))
        }
    }

    #[test]
    fn preserves_truncated_sector_source_errors() {
        let error = match read_root(&mut TruncatedSource) {
            Err(error) => error,
            Ok(_) => panic!("truncated source unexpectedly produced a root"),
        };

        assert_eq!(error.kind(), ErrorKind::Truncated);
        assert!(std::error::Error::source(&error).is_some());
    }

    #[test]
    fn preserves_cached_directory_error_sources() {
        let root = DirEntry {
            name: String::from("."),
            size: ISO_SECTOR as u64,
            extents: vec![FileExtent {
                logical_start: 0,
                lba: 0,
                size: ISO_SECTOR as u32,
                file_unit_size: 0,
                interleave_gap: 0,
            }],
            flags: 0x02,
        };
        let mut source = TruncatedSource;
        let mut iso = TargetedIso::new(&mut source, root.clone());
        let first = match iso.read_directory(&root) {
            Err(error) => error,
            Ok(_) => panic!("truncated directory unexpectedly parsed"),
        };
        let second = match iso.read_directory(&root) {
            Err(error) => error,
            Ok(_) => panic!("cached truncated directory unexpectedly parsed"),
        };

        assert_eq!(first.kind(), ErrorKind::Truncated);
        assert_eq!(second.kind(), ErrorKind::Truncated);
        assert!(std::error::Error::source(&second).is_some());
    }

    struct BlankSource;

    impl SectorSource for BlankSource {
        fn read_lba(&mut self, _: u64) -> io::Result<[u8; ISO_SECTOR]> {
            Ok([0; ISO_SECTOR])
        }

        fn stream_extent<F>(&mut self, _: u64, size: u64, mut feed: F) -> io::Result<u64>
        where
            F: FnMut(&[u8]),
        {
            let zeroes = [0; ISO_SECTOR];
            let mut remaining = size;
            while remaining != 0 {
                let chunk = remaining.min(ISO_SECTOR as u64) as usize;
                feed(&zeroes[..chunk]);
                remaining -= chunk as u64;
            }
            Ok(size)
        }
    }

    fn directory(size: u64) -> DirEntry {
        DirEntry {
            name: String::from("BIG"),
            size,
            extents: vec![FileExtent {
                logical_start: 0,
                lba: 0,
                size: u32::try_from(size).expect("test size fits an extent"),
                file_unit_size: 0,
                interleave_gap: 0,
            }],
            flags: 0x02,
        }
    }

    #[test]
    fn oversized_directory_is_a_limit_not_an_io_failure() {
        let oversized = directory(MAX_BUFFERED_EXTENT + ISO_SECTOR as u64);
        let mut source = BlankSource;
        let mut iso = TargetedIso::new(&mut source, oversized.clone());

        let error = iso
            .read_directory(&oversized)
            .err()
            .expect("oversized directory must be refused");

        assert_eq!(error.kind(), ErrorKind::LimitExceeded);
    }

    #[test]
    fn refused_entry_buffers_report_limit_kind() {
        let error =
            match directory(ISO_SECTOR as u64).read(&mut BlankSource, MAX_BUFFERED_EXTENT + 1) {
                Err(error) => error,
                Ok(_) => panic!("oversized buffer unexpectedly allowed"),
            };

        assert_eq!(error.kind(), io::ErrorKind::FileTooLarge);
    }

    #[derive(Default)]
    struct MemorySource {
        sectors: Vec<[u8; ISO_SECTOR]>,
        chunk_size: usize,
        streamed: Vec<(u64, u64)>,
    }

    impl MemorySource {
        fn with_sectors(sectors: Vec<[u8; ISO_SECTOR]>, chunk_size: usize) -> Self {
            Self {
                sectors,
                chunk_size,
                streamed: Vec::new(),
            }
        }
    }

    impl SectorSource for MemorySource {
        fn read_lba(&mut self, lba: u64) -> io::Result<[u8; ISO_SECTOR]> {
            self.sectors
                .get(usize::try_from(lba).map_err(|_| {
                    io::Error::new(io::ErrorKind::UnexpectedEof, "LBA does not fit")
                })?)
                .copied()
                .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "short image"))
        }

        fn stream_extent<F>(&mut self, lba: u64, size: u64, mut feed: F) -> io::Result<u64>
        where
            F: FnMut(&[u8]),
        {
            self.streamed.push((lba, size));
            let mut offset = 0;
            while offset < size {
                let chunk_size = self.chunk_size.max(1).min((size - offset) as usize);
                let mut chunk = Vec::with_capacity(chunk_size);
                while chunk.len() < chunk_size {
                    let absolute = lba
                        .checked_mul(ISO_SECTOR as u64)
                        .and_then(|base| base.checked_add(offset))
                        .and_then(|base| base.checked_add(chunk.len() as u64))
                        .ok_or_else(|| {
                            io::Error::new(io::ErrorKind::UnexpectedEof, "LBA overflows")
                        })?;
                    let sector = self
                        .sectors
                        .get(usize::try_from(absolute / ISO_SECTOR as u64).map_err(|_| {
                            io::Error::new(io::ErrorKind::UnexpectedEof, "LBA does not fit")
                        })?)
                        .ok_or_else(|| {
                            io::Error::new(io::ErrorKind::UnexpectedEof, "short image")
                        })?;
                    let within_sector = (absolute % ISO_SECTOR as u64) as usize;
                    let take = (chunk_size - chunk.len()).min(ISO_SECTOR - within_sector);
                    chunk.extend_from_slice(&sector[within_sector..within_sector + take]);
                }
                feed(&chunk);
                offset += chunk_size as u64;
            }
            Ok(size)
        }
    }

    fn test_entry(name: &str, lba: u32, size: u32, flags: u8) -> DirEntry {
        DirEntry {
            name: String::from(name),
            size: u64::from(size),
            extents: vec![FileExtent {
                logical_start: 0,
                lba,
                size,
                file_unit_size: 0,
                interleave_gap: 0,
            }],
            flags,
        }
    }

    fn directory_record(name: &str, lba: u32, size: u32, flags: u8) -> Vec<u8> {
        let name = name.as_bytes();
        let length = 33 + name.len() + ((name.len() + 1) % 2);
        let mut record = vec![0; length];
        record[0] = length as u8;
        record[2..6].copy_from_slice(&lba.to_le_bytes());
        record[10..14].copy_from_slice(&size.to_le_bytes());
        record[25] = flags;
        record[32] = name.len() as u8;
        record[33..33 + name.len()].copy_from_slice(name);
        record
    }

    #[test]
    fn rejected_large_directory_does_not_poison_following_lookup() {
        let mut sectors = vec![[0; ISO_SECTOR]; 32];
        let psp = directory_record(
            "PSP_GAME",
            10,
            (MAX_BUFFERED_EXTENT + ISO_SECTOR as u64) as u32,
            0x02,
        );
        let boot = directory_record("BOOT", 20, ISO_SECTOR as u32, 0x02);
        sectors[1][..psp.len()].copy_from_slice(&psp);
        sectors[1][psp.len()..psp.len() + boot.len()].copy_from_slice(&boot);
        let file = directory_record("FILE.BIN", 21, 1, 0);
        sectors[20][..file.len()].copy_from_slice(&file);

        let root = test_entry(".", 1, ISO_SECTOR as u32, 0x02);
        let mut source = MemorySource::with_sectors(sectors, 71);
        let mut iso = TargetedIso::new(&mut source, root);

        let psp_error = match iso.find_file("PSP_GAME/PARAM.SFO") {
            Err(error) => error,
            Ok(_) => panic!("oversized PSP directory must be refused"),
        };
        assert_eq!(psp_error.kind(), ErrorKind::LimitExceeded);
        assert_eq!(
            iso.find_file("BOOT/FILE.BIN")
                .expect("valid directory lookup must remain possible")
                .expect("file must be found")
                .name,
            "FILE.BIN"
        );
    }

    #[test]
    fn final_file_lookup_ignores_same_named_directory() {
        let mut sectors = vec![[0; ISO_SECTOR]; 24];
        let directory = directory_record("FILE.BIN", 20, ISO_SECTOR as u32, 0x02);
        let file = directory_record("FILE.BIN", 21, 1, 0);
        sectors[1][..directory.len()].copy_from_slice(&directory);
        sectors[1][directory.len()..directory.len() + file.len()].copy_from_slice(&file);

        let root = test_entry(".", 1, ISO_SECTOR as u32, 0x02);
        let mut source = MemorySource::with_sectors(sectors, 53);
        let mut iso = TargetedIso::new(&mut source, root);

        assert_eq!(
            iso.find_file("FILE.BIN")
                .expect("lookup must succeed")
                .expect("file must be found")
                .flags,
            0
        );
    }

    #[test]
    fn rejected_overlapping_directory_does_not_claim_earlier_candidate_range() {
        let mut budget = DirectoryBudget::default();
        budget
            .consume_directory(&test_entry("FIRST", 20, ISO_SECTOR as u32, 0x02))
            .expect("first directory must be accepted");
        let overlapping = DirEntry {
            name: String::from("OVERLAP"),
            size: (ISO_SECTOR * 2) as u64,
            extents: vec![
                FileExtent {
                    logical_start: 0,
                    lba: 30,
                    size: ISO_SECTOR as u32,
                    file_unit_size: 0,
                    interleave_gap: 0,
                },
                FileExtent {
                    logical_start: ISO_SECTOR as u64,
                    lba: 20,
                    size: ISO_SECTOR as u32,
                    file_unit_size: 0,
                    interleave_gap: 0,
                },
            ],
            flags: 0x02,
        };

        assert_eq!(
            budget
                .consume_directory(&overlapping)
                .expect_err("overlapping directory must be rejected")
                .kind(),
            ErrorKind::Malformed
        );
        budget
            .consume_directory(&test_entry("UNCLAIMED", 30, ISO_SECTOR as u32, 0x02))
            .expect("rejected candidate must not claim its non-overlapping range");
    }

    #[test]
    fn coalesces_zero_gap_interleave_ranges() {
        let entry = DirEntry {
            name: String::from("CONTIGUOUS"),
            size: (ISO_SECTOR * 3) as u64,
            extents: vec![FileExtent {
                logical_start: 0,
                lba: 42,
                size: (ISO_SECTOR * 3) as u32,
                file_unit_size: 1,
                interleave_gap: 0,
            }],
            flags: 0,
        };

        assert_eq!(directory_physical_ranges(&entry).unwrap(), vec![(42, 45)]);
    }

    #[test]
    fn reads_cross_sector_multi_extent_interleaved_ranges() {
        let mut sectors = vec![[0; ISO_SECTOR]; 16];
        sectors[3].fill(b'A');
        sectors[4].fill(b'B');
        sectors[10].fill(b'C');
        sectors[12].fill(b'D');
        let entry = DirEntry {
            name: String::from("DATA"),
            size: (ISO_SECTOR + 52 + ISO_SECTOR * 2) as u64,
            extents: vec![
                FileExtent {
                    logical_start: 0,
                    lba: 3,
                    size: (ISO_SECTOR + 52) as u32,
                    file_unit_size: 0,
                    interleave_gap: 0,
                },
                FileExtent {
                    logical_start: (ISO_SECTOR + 52) as u64,
                    lba: 10,
                    size: (ISO_SECTOR * 2) as u32,
                    file_unit_size: 1,
                    interleave_gap: 1,
                },
            ],
            flags: 0,
        };
        let root = test_entry(".", 1, 0, 0x02);
        let mut source = MemorySource::with_sectors(sectors, 37);
        let mut iso = TargetedIso::new(&mut source, root);
        let mut buffer = vec![0; 2200];

        iso.read_entry_at(&entry, 2000, &mut buffer)
            .expect("range read must span physical sectors and extents");

        assert_eq!(&buffer[..48], vec![b'A'; 48]);
        assert_eq!(&buffer[48..100], vec![b'B'; 52]);
        assert_eq!(&buffer[100..2148], vec![b'C'; ISO_SECTOR]);
        assert_eq!(&buffer[2148..], vec![b'D'; 52]);
        assert!(!source.streamed.iter().any(|(lba, _)| *lba == 3));
    }

    #[test]
    fn nonfinal_interleaved_extents_preserve_logical_bytes() {
        for first_size in [ISO_SECTOR, ISO_SECTOR + 52, 0] {
            let mut sectors = vec![[0; ISO_SECTOR]; 16];
            sectors[3].fill(b'A');
            sectors[4].fill(b'X');
            sectors[5].fill(b'B');
            sectors[10].fill(b'C');
            sectors[11].fill(b'D');
            let entry = DirEntry {
                name: String::from("DATA"),
                size: (first_size + ISO_SECTOR * 2) as u64,
                extents: vec![
                    FileExtent {
                        logical_start: 0,
                        lba: 3,
                        size: first_size as u32,
                        file_unit_size: 1,
                        interleave_gap: 1,
                    },
                    FileExtent {
                        logical_start: first_size as u64,
                        lba: 10,
                        size: (ISO_SECTOR * 2) as u32,
                        file_unit_size: 0,
                        interleave_gap: 0,
                    },
                ],
                flags: 0,
            };
            let mut expected = vec![b'A'; first_size.min(ISO_SECTOR)];
            expected.resize(first_size, b'B');
            expected.extend_from_slice(&sectors[10]);
            expected.extend_from_slice(&sectors[11]);
            let mut source = MemorySource::with_sectors(sectors, 37);
            let mut streamed = Vec::new();

            assert_eq!(
                entry
                    .stream(&mut source, entry.size, |bytes| {
                        streamed.extend_from_slice(bytes)
                    })
                    .expect("stream must stay within each interleaved extent"),
                expected.len() as u64
            );
            assert_eq!(streamed, expected, "first extent size {first_size}");

            let root = test_entry(".", 1, 0, 0x02);
            let mut iso = TargetedIso::new(&mut source, root);
            let offset = first_size.saturating_sub(48);
            let mut buffer = vec![0; expected.len() - offset];
            iso.read_entry_at(&entry, offset as u64, &mut buffer)
                .expect("range read must concatenate the remaining extent bytes");
            assert_eq!(buffer, expected[offset..], "first extent size {first_size}");
        }
    }

    #[test]
    fn range_reads_start_in_any_parsed_multi_extent() {
        let mut sectors = vec![[0; ISO_SECTOR]; 16];
        for (lba, sector) in sectors.iter_mut().enumerate() {
            for (index, byte) in sector.iter_mut().enumerate() {
                *byte = (lba * 31 + index * 7) as u8;
            }
        }
        let mut records = Vec::new();
        for (lba, size, flags) in [(3, 100, 0x80), (5, 0, 0x80), (6, 2100, 0x80), (9, 52, 0)] {
            records.extend(directory_record("DATA", lba, size, flags));
        }
        let mut parsed_records = 0;
        let mut parser = DirectoryParser::new(&mut parsed_records);
        parser.feed(&records);
        let entry = parser
            .finish()
            .expect("multi-extent records must parse")
            .pop()
            .expect("merged entry exists");
        let mut expected = sectors[3][..100].to_vec();
        expected.extend_from_slice(sectors[6..8].as_flattened().get(..2100).unwrap());
        expected.extend_from_slice(&sectors[9][..52]);
        assert_eq!(entry.size, expected.len() as u64);

        let mut source = MemorySource::with_sectors(sectors, 37);
        let mut iso = TargetedIso::new(&mut source, test_entry(".", 1, 0, 0x02));
        for offset in 0..expected.len() {
            let mut buffer = vec![0; expected.len() - offset];
            iso.read_entry_at(&entry, offset as u64, &mut buffer)
                .expect("range read must stay within the merged extents");
            assert_eq!(buffer, expected[offset..], "offset {offset}");

            let mut byte = [0];
            iso.read_entry_at(&entry, offset as u64, &mut byte)
                .expect("single-byte read must locate its extent");
            assert_eq!(byte[0], expected[offset], "offset {offset}");
        }
    }

    struct ChunkedZeroSource {
        stream_calls: usize,
    }

    impl SectorSource for ChunkedZeroSource {
        fn read_lba(&mut self, _: u64) -> io::Result<[u8; ISO_SECTOR]> {
            Ok([0; ISO_SECTOR])
        }

        fn stream_extent<F>(&mut self, _: u64, size: u64, mut feed: F) -> io::Result<u64>
        where
            F: FnMut(&[u8]),
        {
            self.stream_calls += 1;
            let zeroes = [0; ISO_SECTOR];
            let mut remaining = size;
            while remaining != 0 {
                let chunk = remaining.min(ISO_SECTOR as u64) as usize;
                feed(&zeroes[..chunk]);
                remaining -= chunk as u64;
            }
            Ok(size)
        }
    }

    #[test]
    fn parses_maximum_padded_directory_incrementally() {
        let root = directory(MAX_BUFFERED_EXTENT);
        let mut source = ChunkedZeroSource { stream_calls: 0 };
        let mut iso = TargetedIso::new(&mut source, root.clone());

        assert!(
            iso.read_directory(&root)
                .expect("padded directory must parse")
                .is_empty()
        );
        assert_eq!(source.stream_calls, 1);
    }
}
