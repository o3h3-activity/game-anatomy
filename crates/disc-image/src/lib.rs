//! Optical disc image opening and 2048-byte user-data sector access.
//!
//! [`DiscImage::open`] accepts a CUE sheet (selecting its first data track,
//! which must be `BINARY` media) or a directly supplied ISO/BIN/MDF image,
//! whose sector layout is inferred from sync bytes and the ISO 9660 signature.
//! Raw 2352/2448/2336-byte sectors are addressed by their user data only.

mod cue;

use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::cue::{CueSheet, Track, TrackMode};

/// Categories of CUE sheet, image layout, and image file access failures.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorKind {
    Io,
    Malformed,
    Unsupported,
    Truncated,
    LimitExceeded,
}

/// A CUE sheet, image layout, or image file access failure.
#[derive(Debug)]
pub struct Error {
    kind: ErrorKind,
    message: String,
    source: Option<io::Error>,
}

impl Error {
    pub(crate) fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            source: None,
        }
    }

    pub(crate) fn io(context: impl Into<String>, source: io::Error) -> Self {
        let kind = match source.kind() {
            io::ErrorKind::UnexpectedEof => ErrorKind::Truncated,
            io::ErrorKind::InvalidData => ErrorKind::Malformed,
            io::ErrorKind::FileTooLarge => ErrorKind::LimitExceeded,
            _ => ErrorKind::Io,
        };

        Self {
            kind,
            message: context.into(),
            source: Some(source),
        }
    }

    /// Return the category of this failure.
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Prefix this error's message with `context`, keeping kind and source.
    pub(crate) fn with_context(mut self, context: impl fmt::Display) -> Self {
        self.message = format!("{context}: {}", self.message);
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source.as_ref().map(|source| source as _)
    }
}

/// User-data bytes per sector, as addressed by [`DiscImage::read_lba`].
pub const ISO_SECTOR: usize = 2048;

const RAW_SECTOR: usize = 2352;
const SUBCHANNEL_SECTOR: usize = 2448;
const COOKED_STREAM_CHUNK: usize = ISO_SECTOR * 32;
const RAW_STREAM_SECTORS: usize = 32;
const RAW_STREAM_CHUNK: usize = SUBCHANNEL_SECTOR * RAW_STREAM_SECTORS;

const SYNC: [u8; 12] = [
    0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00,
];

#[derive(Clone, Copy)]
struct Layout {
    sector_size: usize,
    data_offset: usize,
    has_user_data: bool,
}

impl Layout {
    const fn data(sector_size: usize, data_offset: usize) -> Self {
        Self {
            sector_size,
            data_offset,
            has_user_data: true,
        }
    }
}

const MODE1_2048: Layout = Layout::data(ISO_SECTOR, 0);
const MODE1_2336: Layout = Layout::data(2336, 0);
const MODE1_2352: Layout = Layout::data(RAW_SECTOR, 16);
const MODE1_2448: Layout = Layout::data(SUBCHANNEL_SECTOR, 16);
const MODE2_2336: Layout = Layout::data(2336, 8);
const MODE2_2352: Layout = Layout::data(RAW_SECTOR, 24);
const MODE2_2448: Layout = Layout::data(SUBCHANNEL_SECTOR, 24);
const AUDIO: Layout = Layout {
    sector_size: RAW_SECTOR,
    data_offset: 0,
    has_user_data: false,
};

fn layout_for_mode(mode: &TrackMode) -> Option<Layout> {
    Some(match mode {
        TrackMode::Mode1_2048 | TrackMode::CdRom2048 => MODE1_2048,
        TrackMode::Mode1_2336 => MODE1_2336,
        TrackMode::Mode1_2352 => MODE1_2352,
        TrackMode::Mode1_2448 => MODE1_2448,
        TrackMode::Mode2_2336 => MODE2_2336,
        TrackMode::Mode2_2352 => MODE2_2352,
        TrackMode::Mode2_2448 => MODE2_2448,
        TrackMode::Audio => AUDIO,
        TrackMode::Unknown(_) => return None,
    })
}

fn known_layout(track: &Track) -> Result<Layout, Error> {
    layout_for_mode(&track.mode).ok_or_else(|| {
        let TrackMode::Unknown(mode) = &track.mode else {
            unreachable!("every named track mode has a layout");
        };

        Error::new(
            ErrorKind::Unsupported,
            format!(
                "unsupported CUE track mode {mode:?} in TRACK {:02}",
                track.number
            ),
        )
    })
}

#[derive(Clone, Copy)]
struct TrackByteRange {
    stored_start: u64,
    program_start: u64,
    end: u64,
}

fn offset_overflow() -> Error {
    Error::new(ErrorKind::Malformed, "CUE track offset overflow")
}

fn earliest_frame(track: &Track) -> Result<u64, Error> {
    track.earliest_index().map(cue::Msf::frames).ok_or_else(|| {
        Error::new(
            ErrorKind::Malformed,
            format!("TRACK {:02} has no INDEX", track.number),
        )
    })
}

fn program_frame(track: &Track) -> Result<u64, Error> {
    track.program_index().map(cue::Msf::frames).ok_or_else(|| {
        Error::new(
            ErrorKind::Malformed,
            format!("TRACK {:02} has no INDEX 01", track.number),
        )
    })
}

/// Locate the program area of `tracks[selected]` within its `file_size`-byte
/// media file. Only the tracks before it and the start of the following track
/// determine its range, so unrelated later tracks may use unknown modes.
fn track_byte_range(
    tracks: &[Track],
    selected: usize,
    layout: Layout,
    file_size: u64,
) -> Result<TrackByteRange, Error> {
    let mut stored_start = 0u64;
    let mut previous: Option<(u64, u64)> = None;

    for (index, track) in tracks[..=selected].iter().enumerate() {
        let sector_size = if index == selected {
            layout.sector_size
        } else {
            known_layout(track)?.sector_size
        } as u64;
        let stored_frame = earliest_frame(track)?;

        stored_start = match previous {
            None => stored_frame.checked_mul(sector_size),
            Some((previous_frame, previous_sector_size)) => {
                let frames = stored_frame.checked_sub(previous_frame).ok_or_else(|| {
                    Error::new(
                        ErrorKind::Malformed,
                        format!(
                            "TRACK {:02} begins before the preceding track",
                            track.number
                        ),
                    )
                })?;

                frames
                    .checked_mul(previous_sector_size)
                    .and_then(|bytes| stored_start.checked_add(bytes))
            }
        }
        .ok_or_else(offset_overflow)?;

        previous = Some((stored_frame, sector_size));
    }

    let track = &tracks[selected];
    let (stored_frame, sector_size) = previous.expect("selected track was visited");
    let program_frames = program_frame(track)?
        .checked_sub(stored_frame)
        .expect("INDEX 01 is not earlier than the earliest index");
    let program_start = program_frames
        .checked_mul(sector_size)
        .and_then(|bytes| stored_start.checked_add(bytes))
        .ok_or_else(offset_overflow)?;

    let end = match tracks.get(selected + 1) {
        Some(next) => {
            let frames = earliest_frame(next)?
                .checked_sub(stored_frame)
                .ok_or_else(|| {
                    Error::new(
                        ErrorKind::Malformed,
                        format!("TRACK {:02} begins before the preceding track", next.number),
                    )
                })?;
            let end = frames
                .checked_mul(sector_size)
                .and_then(|bytes| stored_start.checked_add(bytes))
                .ok_or_else(offset_overflow)?;

            if program_start > end {
                return Err(Error::new(
                    ErrorKind::Malformed,
                    format!(
                        "TRACK {:02} INDEX 01 is after the start of TRACK {:02}",
                        track.number, next.number
                    ),
                ));
            }

            end
        }
        None => file_size,
    };

    if program_start > end {
        return Err(Error::new(
            ErrorKind::Truncated,
            format!(
                "CUE TRACK {:02} needs bytes {program_start}..{end}, but its file has {file_size} bytes",
                track.number
            ),
        ));
    }

    Ok(TrackByteRange {
        stored_start,
        program_start,
        end,
    })
}

/// An opened image restricted to its selected data track's user-data sectors.
pub struct DiscImage {
    image_path: PathBuf,
    layout: Layout,
    sector_count: u64,
    data_start: u64,
    file: File,
}

/// A selected data track, before requiring whole sectors for filesystem access.
/// A volume header can be complete even when the rest of the track is not.
pub struct DiscTrack {
    image_path: PathBuf,
    file: File,
    layout: Layout,
    // Filesystem access needs the entire range. A header only needs a known
    // track-one boundary and enough physical bytes before it.
    range: Result<TrackByteRange, Error>,
    prefix_end: Option<u64>,
}

impl DiscTrack {
    /// Open the first data track of a CUE sheet or a directly supplied image.
    /// Errors confined to later tracks or a missing tail are reported by
    /// [`Self::into_image`] when sector zero can still be read safely.
    ///
    /// # Errors
    ///
    /// Returns an error for unreadable files, malformed or unsupported CUE
    /// sheets, unrecognizable layouts, or track bounds outside the image.
    pub fn open(input: &Path) -> Result<Self, Error> {
        if input
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("cue"))
        {
            let mut cue_file = File::open(input).map_err(|error| {
                Error::io(format!("cannot read CUE sheet {}", input.display()), error)
            })?;
            let cue_size = cue_file
                .metadata()
                .map_err(|error| {
                    Error::io(format!("cannot stat CUE sheet {}", input.display()), error)
                })?
                .len();

            if cue_size > cue::MAX_CUE_BYTES as u64 {
                return Err(Error::new(
                    ErrorKind::LimitExceeded,
                    format!(
                        "CUE sheet {} exceeds {} bytes",
                        input.display(),
                        cue::MAX_CUE_BYTES
                    ),
                ));
            }

            let mut bytes = Vec::with_capacity(cue_size as usize);
            cue_file
                .by_ref()
                .take(cue::MAX_CUE_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|error| {
                    Error::io(format!("cannot read CUE sheet {}", input.display()), error)
                })?;
            drop(cue_file);
            let in_cue =
                |error: Error| error.with_context(format!("CUE sheet {}", input.display()));
            let cue = CueSheet::parse(&bytes).map_err(in_cue)?;

            let mut selected = None;

            'files: for (media_index, media) in cue.files.iter().enumerate() {
                for (track_index, track) in media.tracks.iter().enumerate() {
                    // An unknown mode before the first data track might be
                    // that data track, so it cannot be skipped safely.
                    let layout = known_layout(track).map_err(in_cue)?;

                    if layout.has_user_data {
                        selected = Some((media_index, track_index, layout));

                        break 'files;
                    }
                }
            }

            let (media_index, track_index, mut layout) = selected.ok_or_else(|| {
                in_cue(Error::new(
                    ErrorKind::Unsupported,
                    "CUE sheet contains no data TRACK",
                ))
            })?;
            let media = &cue.files[media_index];

            if !media.file_type.eq_ignore_ascii_case("BINARY") {
                return Err(in_cue(Error::new(
                    ErrorKind::Unsupported,
                    format!(
                        "unsupported CUE FILE type {:?}; data tracks require BINARY media",
                        media.file_type
                    ),
                )));
            }

            let image = media.resolve_path(input);
            let mut file = File::open(&image).map_err(|error| {
                Error::io(format!("cannot open image {}", image.display()), error)
            })?;
            let size = file
                .metadata()
                .map_err(|error| Error::io(format!("cannot stat {}", image.display()), error))?
                .len();
            let track = &media.tracks[track_index];
            let track_one = media_index == 0 && track_index == 0 && track.number == 1;
            if track_one
                && layout.sector_size != SUBCHANNEL_SECTOR
                && earliest_frame(track).map_err(in_cue)? == 0
            {
                let toc = program_frame(track).map_err(in_cue)? + 16;
                let next = media
                    .tracks
                    .get(1)
                    .map(earliest_frame)
                    .transpose()
                    .map_err(in_cue)?;
                // Don't let sync-like bytes from an audio track override a
                // short data track's declared framing.
                let limit = next.map_or(size, |end| size.min(end * layout.sector_size as u64));
                if let Some(detected) = Self::probe_cd_layout(&mut file, &image, limit, toc)? {
                    layout = detected;
                }
            }

            let range =
                track_byte_range(&media.tracks, track_index, layout, size).map_err(in_cue)?;
            let prefix_end = (track_one && range.stored_start == 0).then_some(range.end.min(size));
            let range = if let Some(error) = cue.tail_error {
                Err(in_cue(error))
            } else if range.end > size {
                Err(in_cue(Error::new(
                    ErrorKind::Truncated,
                    format!(
                        "CUE TRACK {:02} ends at {}, but its file has {size} bytes",
                        track.number, range.end
                    ),
                )))
            } else {
                Ok(range)
            };

            Ok(Self {
                image_path: image,
                file,
                layout,
                range,
                prefix_end,
            })
        } else {
            let mut file = File::open(input).map_err(|error| {
                Error::io(format!("cannot open image {}", input.display()), error)
            })?;
            let size = file
                .metadata()
                .map_err(|error| Error::io(format!("cannot stat {}", input.display()), error))?
                .len();
            let layout = Self::infer_layout(&mut file, input, size)?;

            Ok(Self {
                image_path: input.to_path_buf(),
                file,
                layout,
                range: Ok(TrackByteRange {
                    stored_start: 0,
                    program_start: 0,
                    end: size,
                }),
                prefix_end: Some(size),
            })
        }
    }

    /// Read a user-data prefix at absolute sector zero, not relative to INDEX 01.
    /// Returns `false` if sector zero does not belong to data track 1.
    ///
    /// # Errors
    ///
    /// The prefix must fit in one user-data sector and be present on disk.
    pub fn read_track_one_prefix(&mut self, prefix: &mut [u8]) -> Result<bool, Error> {
        let Some(end) = self.prefix_end else {
            return Ok(false);
        };

        if prefix.len() > ISO_SECTOR {
            return Err(Error::new(
                ErrorKind::LimitExceeded,
                "prefix exceeds one sector",
            ));
        }

        let offset = self.layout.data_offset as u64;
        if offset + prefix.len() as u64 > end {
            return Err(Error::new(ErrorKind::Truncated, "truncated track 1 header"));
        }

        self.file
            .seek(SeekFrom::Start(offset))
            .and_then(|_| self.file.read_exact(prefix))
            .map_err(|error| Error::io("cannot read track 1 header", error))?;
        Ok(true)
    }

    /// Access the program area starting at INDEX 01 as whole sectors.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid CUE tail, a range outside the media
    /// file, or a program area ending partway through a sector.
    pub fn into_image(self) -> Result<DiscImage, Error> {
        let range = self.range?;
        let data_bytes = range.end - range.program_start;
        let sector_size = self.layout.sector_size as u64;
        if !data_bytes.is_multiple_of(sector_size) {
            return Err(Error::new(
                ErrorKind::Truncated,
                format!(
                    "{} has a truncated or misaligned {sector_size}-byte sector range",
                    self.image_path.display()
                ),
            ));
        }

        Ok(DiscImage {
            image_path: self.image_path,
            layout: self.layout,
            sector_count: data_bytes / sector_size,
            data_start: range.program_start,
            file: self.file,
        })
    }

    /// Stock rcheevos probes the descriptor at INDEX 01 + 16. Sync identifies
    /// the stride; only an XA-positioned CD001 selects the 24-byte header.
    fn probe_cd_layout(
        file: &mut File,
        path: &Path,
        size: u64,
        toc: u64,
    ) -> Result<Option<Layout>, Error> {
        let mut header = [0; 32];
        if toc * RAW_SECTOR as u64 + header.len() as u64 > size {
            return Ok(None);
        }

        for stride in [RAW_SECTOR, 2336, ISO_SECTOR] {
            file.seek(SeekFrom::Start(toc * stride as u64))
                .and_then(|_| file.read_exact(&mut header))
                .map_err(|error| {
                    Error::io(
                        format!("cannot probe CD layout of {}", path.display()),
                        error,
                    )
                })?;
            if stride == ISO_SECTOR {
                if &header[1..6] == b"CD001" {
                    return Ok(Some(MODE1_2048));
                }
            } else if header[..12] == SYNC {
                let offset = if &header[25..30] == b"CD001" { 24 } else { 16 };
                return Ok(Some(Layout::data(stride, offset)));
            }
        }
        Ok(None)
    }

    fn infer_layout(file: &mut File, path: &Path, size: u64) -> Result<Layout, Error> {
        let mut head = [0u8; 16];
        let has_head = file.read_exact(&mut head).map(|()| true).or_else(|error| {
            if error.kind() == io::ErrorKind::UnexpectedEof {
                Ok(false)
            } else {
                Err(Error::io(
                    format!("cannot read disc image header of {}", path.display()),
                    error,
                ))
            }
        })?;

        if let Some(layout) = Self::probe_cd_layout(file, path, size, 16)? {
            return Ok(layout);
        }

        if has_head && head[..12] == SYNC {
            let layouts = match head[15] {
                2 => [MODE2_2352, MODE2_2448],
                1 => [MODE1_2352, MODE1_2448],
                mode => {
                    return Err(Error::new(
                        ErrorKind::Unsupported,
                        format!("{} uses unsupported raw sector mode {mode}", path.display()),
                    ));
                }
            };

            for layout in layouts {
                if Self::has_iso9660_signature(file, size, layout)? {
                    return Ok(layout);
                }
            }

            return Ok(layouts
                .into_iter()
                .find(|layout| size.is_multiple_of(layout.sector_size as u64))
                .unwrap_or(layouts[0]));
        }

        for layout in [MODE1_2048, MODE2_2336, MODE1_2336, MODE1_2352, MODE2_2352] {
            if Self::has_iso9660_signature(file, size, layout)? {
                return Ok(layout);
            }
        }

        if size.is_multiple_of(RAW_SECTOR as u64) {
            return Ok(MODE2_2352);
        }

        if size.is_multiple_of(ISO_SECTOR as u64) {
            return Ok(MODE1_2048);
        }

        if size.is_multiple_of(2336) {
            return Ok(MODE2_2336);
        }

        Err(Error::new(
            ErrorKind::Unsupported,
            format!("{} is not a recognizable disc image", path.display()),
        ))
    }

    fn has_iso9660_signature(file: &mut File, size: u64, layout: Layout) -> Result<bool, Error> {
        let offset = 16 * layout.sector_size as u64 + layout.data_offset as u64 + 1;

        if offset.checked_add(5).is_none_or(|end| end > size) {
            return Ok(false);
        }

        file.seek(SeekFrom::Start(offset))
            .and_then(|_| {
                let mut signature = [0u8; 5];
                file.read_exact(&mut signature)?;

                Ok(signature == *b"CD001")
            })
            .map_err(|error| Error::io("cannot probe ISO signature", error))
    }
}

impl DiscImage {
    /// Open a CUE-described binary image or a directly supplied ISO/BIN/MDF.
    ///
    /// # Errors
    ///
    /// Returns an error for unreadable files, malformed or unsupported CUE
    /// sheets, unrecognizable layouts, or truncated/misaligned sector ranges.
    pub fn open(input: &Path) -> Result<Self, Error> {
        DiscTrack::open(input)?.into_image()
    }

    /// Read the user data of one logical sector.
    ///
    /// # Errors
    ///
    /// Returns `UnexpectedEof` for an LBA outside the data track, or an I/O error.
    pub fn read_lba(&mut self, lba: u64) -> io::Result<[u8; ISO_SECTOR]> {
        if lba >= self.sector_count {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("LBA {lba} is outside {}", self.image_path.display()),
            ));
        }

        let offset = self.byte_offset(lba, "LBA")?;
        let mut sector = [0u8; ISO_SECTOR];
        self.file.seek(SeekFrom::Start(offset))?;
        self.file.read_exact(&mut sector)?;

        Ok(sector)
    }

    /// Feed `size` bytes of user data starting at `lba` to `feed`, returning
    /// the number of bytes streamed.
    ///
    /// # Errors
    ///
    /// Returns `UnexpectedEof` if the extent leaves the data track, or an I/O error.
    pub fn stream_extent<F>(&mut self, lba: u64, size: u64, mut feed: F) -> io::Result<u64>
    where
        F: FnMut(&[u8]),
    {
        let sectors = size.div_ceil(ISO_SECTOR as u64);

        if lba
            .checked_add(sectors)
            .is_none_or(|end| end > self.sector_count)
        {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "extent exceeds the selected data track",
            ));
        }

        if size == 0 {
            return Ok(0);
        }

        if self.layout.sector_size == ISO_SECTOR && self.layout.data_offset == 0 {
            let offset = self.byte_offset(lba, "extent")?;
            self.file.seek(SeekFrom::Start(offset))?;
            let mut bytes = [0u8; COOKED_STREAM_CHUNK];
            let mut remaining = size;

            while remaining != 0 {
                let take = remaining.min(COOKED_STREAM_CHUNK as u64) as usize;
                self.file.read_exact(&mut bytes[..take])?;
                feed(&bytes[..take]);
                remaining -= take as u64;
            }

            return Ok(size);
        }

        let offset = self.byte_offset(lba, "extent")? - self.layout.data_offset as u64;
        self.file.seek(SeekFrom::Start(offset))?;

        if sectors == 1 {
            let mut sector = [0u8; SUBCHANNEL_SECTOR];
            self.file
                .read_exact(&mut sector[..self.layout.sector_size])?;
            feed(&sector[self.layout.data_offset..self.layout.data_offset + size as usize]);
            return Ok(size);
        }

        let mut bytes = [0u8; RAW_STREAM_CHUNK];
        let mut remaining = size;
        let mut remaining_sectors = sectors;

        while remaining_sectors != 0 {
            let batch_sectors = remaining_sectors.min(RAW_STREAM_SECTORS as u64) as usize;
            let batch_bytes = batch_sectors * self.layout.sector_size;
            self.file.read_exact(&mut bytes[..batch_bytes])?;

            for sector in bytes[..batch_bytes].chunks_exact(self.layout.sector_size) {
                let take = remaining.min(ISO_SECTOR as u64) as usize;
                feed(&sector[self.layout.data_offset..self.layout.data_offset + take]);
                remaining -= take as u64;
            }

            remaining_sectors -= batch_sectors as u64;
        }

        Ok(size)
    }

    fn byte_offset(&self, lba: u64, context: &str) -> io::Result<u64> {
        lba.checked_mul(self.layout.sector_size as u64)
            .and_then(|offset| offset.checked_add(self.data_start))
            .and_then(|offset| offset.checked_add(self.layout.data_offset as u64))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{context} byte offset overflow"),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_image_open_error_sources() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock is after the Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "disc-image-missing-{}-{nonce}.iso",
            std::process::id()
        ));
        let error = match DiscImage::open(&path) {
            Err(error) => error,
            Ok(_) => panic!("missing image unexpectedly opened"),
        };

        assert_eq!(error.kind(), ErrorKind::Io);
        assert!(std::error::Error::source(&error).is_some());
    }

    fn temp_dir(label: &str) -> PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock is after the Unix epoch")
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("disc-image-{label}-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn open_cue(label: &str, cue: &str, bin_bytes: usize) -> Result<DiscImage, Error> {
        let dir = temp_dir(label);
        std::fs::write(dir.join("disc.bin"), vec![0u8; bin_bytes]).expect("write bin");
        std::fs::write(dir.join("disc.cue"), cue).expect("write cue");
        let result = DiscImage::open(&dir.join("disc.cue"));
        std::fs::remove_dir_all(&dir).expect("remove temp dir");
        result
    }

    fn ranges(cue: &str, selected: usize, file_size: u64) -> Result<TrackByteRange, Error> {
        let sheet = CueSheet::parse(cue.as_bytes()).expect("CUE sheet parses");
        let tracks = &sheet.files[0].tracks;
        track_byte_range(
            tracks,
            selected,
            known_layout(&tracks[selected])?,
            file_size,
        )
    }

    fn raw_payload_byte(logical_sector: usize, byte: usize) -> u8 {
        (logical_sector as u8)
            .wrapping_mul(31)
            .wrapping_add((byte as u8).wrapping_mul(17))
            .wrapping_add((byte >> 8) as u8)
    }

    fn raw_cue_fixture(label: &str, mode: &str, layout: Layout, data_sectors: usize) -> PathBuf {
        let dir = temp_dir(label);
        let data_start = RAW_SECTOR;
        let mut bytes = vec![0xA5; data_start + data_sectors * layout.sector_size + RAW_SECTOR];

        for logical_sector in 0..data_sectors {
            let sector_start = data_start + logical_sector * layout.sector_size;
            bytes[sector_start..sector_start + layout.sector_size].fill(0x5C);

            for byte in 0..ISO_SECTOR {
                bytes[sector_start + layout.data_offset + byte] =
                    raw_payload_byte(logical_sector, byte);
            }
        }

        std::fs::write(dir.join("disc.bin"), bytes).expect("write raw bin");
        std::fs::write(
            dir.join("disc.cue"),
            format!(
                "FILE \"disc.bin\" BINARY\nTRACK 01 AUDIO\nINDEX 01 00:00:00\nTRACK 02 {mode}\nINDEX 01 00:00:01\nTRACK 03 AUDIO\nINDEX 01 00:00:{:02}\n",
                data_sectors + 1
            ),
        )
        .expect("write raw cue");
        dir
    }

    #[test]
    fn unknown_modes_after_the_data_track_are_ignored() {
        let image = open_cue(
            "later-cdg",
            "FILE \"disc.bin\" BINARY\nTRACK 01 MODE1/2048\nINDEX 01 00:00:00\nTRACK 02 CDG\nINDEX 01 00:00:10\n",
            20 * ISO_SECTOR,
        )
        .unwrap_or_else(|error| panic!("data track rejected: {error}"));

        assert_eq!(image.sector_count, 10);
    }

    #[test]
    fn unknown_modes_before_the_data_track_are_unsupported() {
        let error = match open_cue(
            "leading-cdi",
            "FILE \"disc.bin\" BINARY\nTRACK 01 CDI/2352\nINDEX 01 00:00:00\nTRACK 02 MODE1/2048\nINDEX 01 00:00:10\n",
            20 * ISO_SECTOR,
        ) {
            Err(error) => error,
            Ok(_) => panic!("ambiguous leading track unexpectedly accepted"),
        };

        assert_eq!(error.kind(), ErrorKind::Unsupported);
        assert!(error.to_string().contains("disc.cue"), "{error}");
        assert!(error.to_string().contains("CDI/2352"), "{error}");
    }

    #[test]
    fn program_start_past_the_next_track_is_malformed_not_truncated() {
        let error = match ranges(
            "FILE \"disc.bin\" BINARY\nTRACK 01 MODE1/2048\nINDEX 00 00:00:00\nINDEX 01 00:00:20\nTRACK 02 MODE1/2048\nINDEX 01 00:00:10\n",
            0,
            40 * ISO_SECTOR as u64,
        ) {
            Err(error) => error,
            Ok(_) => panic!("overlapping tracks unexpectedly accepted"),
        };

        assert_eq!(error.kind(), ErrorKind::Malformed);
    }

    #[test]
    fn short_or_misaligned_final_tracks_are_truncated() {
        let cue = "FILE \"disc.bin\" BINARY\nTRACK 01 MODE2/2352\nINDEX 01 00:00:02\n";

        for file_size in [RAW_SECTOR, 3 * RAW_SECTOR + 1] {
            let error = match open_cue("short-or-misaligned", cue, file_size) {
                Err(error) => error,
                Ok(_) => panic!("{file_size}-byte track unexpectedly accepted"),
            };

            assert_eq!(error.kind(), ErrorKind::Truncated, "{file_size}: {error}");
        }

        let range = ranges(cue, 0, 3 * RAW_SECTOR as u64).expect("aligned track");
        assert_eq!(range.program_start, 2 * RAW_SECTOR as u64);
        assert_eq!(range.end, 3 * RAW_SECTOR as u64);
    }

    #[test]
    fn cue_parse_errors_name_the_sheet_and_line() {
        let error = match open_cue(
            "bad-index",
            "REM test\r\nFILE \"disc.bin\" BINARY\r\nTRACK 01 MODE1/2048\r\nINDEX 01 00:60:00\r\n",
            ISO_SECTOR,
        ) {
            Err(error) => error,
            Ok(_) => panic!("bad INDEX time unexpectedly accepted"),
        };

        assert_eq!(error.kind(), ErrorKind::Malformed);
        assert!(
            error.to_string().contains("disc.cue: CUE line 4"),
            "{error}"
        );
    }
    #[test]
    fn raw_extent_streams_layouts_across_batches_and_cue_track_bounds() {
        const DATA_SECTORS: usize = RAW_STREAM_SECTORS + 2;
        const FULL_SIZE: usize = DATA_SECTORS * ISO_SECTOR;
        const PARTIAL_SIZE: usize = RAW_STREAM_SECTORS * ISO_SECTOR + 731;

        for (mode, layout) in [
            ("MODE1/2336", MODE1_2336),
            ("MODE1/2352", MODE1_2352),
            ("MODE1/2448", MODE1_2448),
            ("MODE2/2336", MODE2_2336),
            ("MODE2/2352", MODE2_2352),
            ("MODE2/2448", MODE2_2448),
        ] {
            let dir = raw_cue_fixture("raw-layout", mode, layout, DATA_SECTORS);
            let mut image = DiscImage::open(&dir.join("disc.cue"))
                .unwrap_or_else(|error| panic!("{mode} image rejected: {error}"));
            let mut actual = Vec::new();
            let expected = (0..FULL_SIZE)
                .map(|byte| raw_payload_byte(byte / ISO_SECTOR, byte % ISO_SECTOR))
                .collect::<Vec<_>>();

            assert_eq!(image.sector_count, DATA_SECTORS as u64, "{mode}");
            assert_eq!(
                image
                    .stream_extent(0, FULL_SIZE as u64, |chunk| actual.extend_from_slice(chunk))
                    .unwrap_or_else(|error| panic!("{mode} full extent failed: {error}")),
                FULL_SIZE as u64
            );
            assert_eq!(actual, expected, "{mode}");

            actual.clear();
            assert_eq!(
                image
                    .stream_extent(0, PARTIAL_SIZE as u64, |chunk| actual
                        .extend_from_slice(chunk))
                    .unwrap_or_else(|error| panic!("{mode} partial extent failed: {error}")),
                PARTIAL_SIZE as u64
            );
            assert_eq!(actual, expected[..PARTIAL_SIZE], "{mode}");

            let error = image
                .stream_extent(DATA_SECTORS as u64 - 1, ISO_SECTOR as u64 + 1, |_| {})
                .expect_err("extent may not cross the selected track end");
            assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof, "{mode}");

            let mut fed = false;
            assert_eq!(
                image
                    .stream_extent(DATA_SECTORS as u64, 0, |_| fed = true)
                    .expect("empty extent at track end"),
                0,
                "{mode}"
            );
            assert!(!fed, "{mode}");

            let error = image
                .stream_extent(DATA_SECTORS as u64 + 1, 0, |_| {})
                .expect_err("empty extent past track end");
            assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof, "{mode}");

            drop(image);
            std::fs::remove_dir_all(dir).expect("remove raw fixture");
        }
    }

    #[test]
    fn raw_extent_reports_byte_offset_overflow() {
        let dir = temp_dir("raw-extent-overflow");
        let path = dir.join("disc.bin");
        std::fs::write(&path, []).expect("write empty image");
        let file = File::open(&path).expect("open empty image");
        let mut image = DiscImage {
            image_path: path,
            layout: MODE2_2352,
            sector_count: 1,
            data_start: u64::MAX,
            file,
        };

        let error = image
            .stream_extent(0, 1, |_| {})
            .expect_err("overflowing byte offset");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);

        drop(image);
        std::fs::remove_dir_all(dir).expect("remove overflow fixture");
    }
}
