//! Minimal, bounded CUE sheet parser for binary CD images.

use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::os::unix::ffi::OsStringExt;

use crate::{Error, ErrorKind};

pub(crate) const MAX_CUE_BYTES: usize = 4 << 20;
const MAX_MEDIA_FILES: usize = 256;
const MAX_TRACKS: usize = 256;
const MAX_INDICES: usize = 4096;

#[derive(Clone, Copy)]
pub(crate) struct Msf {
    m: u8,
    s: u8,
    f: u8,
}

impl Msf {
    fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split(':');
        let m = parts.next()?.trim().parse().ok()?;
        let s = parts.next()?.trim().parse().ok()?;
        let f = parts.next()?.trim().parse().ok()?;

        if parts.next().is_none() && s < 60 && f < 75 {
            Some(Self { m, s, f })
        } else {
            None
        }
    }

    pub(crate) fn frames(self) -> u64 {
        (u64::from(self.m) * 60 + u64::from(self.s)) * 75 + u64::from(self.f)
    }
}

#[derive(Clone)]
pub(crate) enum TrackMode {
    Audio,
    CdRom2048,
    Mode1_2048,
    Mode1_2336,
    Mode1_2352,
    Mode1_2448,
    Mode2_2336,
    Mode2_2352,
    Mode2_2448,
    /// A syntactically valid mode without a supported sector layout (for
    /// example `CDG` or `CDI/2352`). It is rejected only if a selected track
    /// depends on its layout, matching rcheevos' tolerance for such sheets.
    Unknown(String),
}

impl TrackMode {
    fn parse(text: &str) -> Self {
        const KNOWN: [(&str, TrackMode); 9] = [
            ("AUDIO", TrackMode::Audio),
            ("CDROM/2048", TrackMode::CdRom2048),
            ("MODE1/2048", TrackMode::Mode1_2048),
            ("MODE1/2336", TrackMode::Mode1_2336),
            ("MODE1/2352", TrackMode::Mode1_2352),
            ("MODE1/2448", TrackMode::Mode1_2448),
            ("MODE2/2336", TrackMode::Mode2_2336),
            ("MODE2/2352", TrackMode::Mode2_2352),
            ("MODE2/2448", TrackMode::Mode2_2448),
        ];

        KNOWN
            .into_iter()
            .find_map(|(name, mode)| text.eq_ignore_ascii_case(name).then_some(mode))
            .unwrap_or_else(|| Self::Unknown(text.to_owned()))
    }
}

#[derive(Clone)]
pub(crate) struct Index {
    pub(crate) number: u32,
    pub(crate) time: Msf,
}

#[derive(Clone)]
pub(crate) struct Track {
    pub(crate) number: u32,
    pub(crate) mode: TrackMode,
    pub(crate) indices: Vec<Index>,
}

impl Track {
    pub(crate) fn earliest_index(&self) -> Option<Msf> {
        self.indices
            .iter()
            .map(|index| index.time)
            .min_by_key(|time| time.frames())
    }

    pub(crate) fn program_index(&self) -> Option<Msf> {
        self.indices
            .iter()
            .find(|index| index.number == 1)
            .map(|index| index.time)
    }
}

#[derive(Clone)]
pub(crate) struct MediaFile {
    path: PathBuf,
    pub(crate) file_type: String,
    pub(crate) tracks: Vec<Track>,
}

impl MediaFile {
    pub(crate) fn resolve_path(&self, cue_path: &Path) -> PathBuf {
        cue_path.parent().unwrap_or(Path::new(".")).join(&self.path)
    }
}

pub(crate) struct CueSheet {
    pub(crate) files: Vec<MediaFile>,
    // A later track may be broken even though sector zero is fully described.
    pub(crate) tail_error: Option<Error>,
}

impl CueSheet {
    /// Parse CUE directives while retaining native `FILE` filename bytes.
    /// Errors name the 1-based line on which they were found.
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_CUE_BYTES {
            return Err(Error::new(
                ErrorKind::LimitExceeded,
                format!("CUE sheet exceeds {MAX_CUE_BYTES} bytes"),
            ));
        }

        let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
        let mut parser = Parser::default();
        let tail_error = match parser.parse_lines(bytes) {
            Ok(()) => None,
            Err(error) if error.kind() == ErrorKind::Malformed && parser.past_first_track() => {
                Some(error)
            }
            Err(error) => return Err(error),
        };

        Ok(Self {
            files: parser.files,
            tail_error,
        })
    }
}

#[derive(Default)]
struct Parser {
    files: Vec<MediaFile>,
    track_count: usize,
    index_count: usize,
}

impl Parser {
    fn past_first_track(&self) -> bool {
        self.files.first().is_some_and(|file| {
            (self.files.len() > 1 || file.tracks.len() > 1)
                && file
                    .tracks
                    .first()
                    .is_some_and(|track| track.number == 1 && track.program_index().is_some())
        })
    }

    fn parse_lines(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let mut line_number = 0usize;

        for physical_line in bytes.split(|byte| *byte == b'\n') {
            // CRLF ends one line; any other CR also terminates a directive
            // (classic Mac line endings).
            let physical_line = physical_line.strip_suffix(b"\r").unwrap_or(physical_line);

            for line in physical_line.split(|byte| *byte == b'\r') {
                line_number += 1;
                self.directive(trim_ascii(line))
                    .map_err(|error| error.with_context(format!("CUE line {line_number}")))?;
            }
        }

        self.validate()
    }

    fn directive(&mut self, line: &[u8]) -> Result<(), Error> {
        let split = line
            .iter()
            .position(|byte| byte.is_ascii_whitespace())
            .unwrap_or(line.len());
        let (command, tail) = line.split_at(split);
        let rest = trim_ascii(tail);

        if command.eq_ignore_ascii_case(b"FILE") {
            self.file(rest)
        } else if command.eq_ignore_ascii_case(b"TRACK") {
            self.track(rest)
        } else if command.eq_ignore_ascii_case(b"INDEX") {
            self.index(rest)
        } else {
            // Blank lines, REM, CD-TEXT, PREGAP/POSTGAP, CATALOG, FLAGS, and
            // vendor directives do not affect sector addressing; ignore them
            // as rcheevos does.
            Ok(())
        }
    }

    fn file(&mut self, rest: &[u8]) -> Result<(), Error> {
        if self.files.len() == MAX_MEDIA_FILES {
            return Err(Error::new(
                ErrorKind::LimitExceeded,
                format!("CUE sheet exceeds {MAX_MEDIA_FILES} FILE directives"),
            ));
        }

        let (path, file_type) = split_file(rest)?;

        if path.as_os_str().is_empty() {
            return Err(Error::new(
                ErrorKind::Malformed,
                "FILE requires a media filename",
            ));
        }

        self.files.push(MediaFile {
            path,
            file_type: file_type.unwrap_or_default(),
            tracks: Vec::new(),
        });

        Ok(())
    }

    fn track(&mut self, rest: &[u8]) -> Result<(), Error> {
        if self.track_count == MAX_TRACKS {
            return Err(Error::new(
                ErrorKind::LimitExceeded,
                format!("CUE sheet exceeds {MAX_TRACKS} TRACK directives"),
            ));
        }

        let (number, mode_text) = number_and_value(rest, "TRACK", "mode")?;
        let file = self
            .files
            .last_mut()
            .ok_or_else(|| Error::new(ErrorKind::Malformed, "TRACK before FILE"))?;

        file.tracks.push(Track {
            number,
            mode: TrackMode::parse(mode_text),
            indices: Vec::new(),
        });
        self.track_count += 1;

        Ok(())
    }

    fn index(&mut self, rest: &[u8]) -> Result<(), Error> {
        if self.index_count == MAX_INDICES {
            return Err(Error::new(
                ErrorKind::LimitExceeded,
                format!("CUE sheet exceeds {MAX_INDICES} INDEX directives"),
            ));
        }

        let (number, time_text) = number_and_value(rest, "INDEX", "time")?;
        let time = Msf::parse(time_text).ok_or_else(|| {
            Error::new(ErrorKind::Malformed, format!("bad INDEX time: {time_text}"))
        })?;

        let track = self
            .files
            .last_mut()
            .and_then(|file| file.tracks.last_mut())
            .ok_or_else(|| Error::new(ErrorKind::Malformed, "INDEX before TRACK"))?;

        track.indices.push(Index { number, time });
        self.index_count += 1;

        Ok(())
    }

    fn validate(&self) -> Result<(), Error> {
        if self.files.iter().all(|file| file.tracks.is_empty()) {
            return Err(Error::new(
                ErrorKind::Malformed,
                "CUE sheet contains no TRACK",
            ));
        }

        for track in self.files.iter().flat_map(|file| &file.tracks) {
            if track.program_index().is_none() {
                return Err(Error::new(
                    ErrorKind::Malformed,
                    format!("TRACK {:02} has no INDEX 01", track.number),
                ));
            }
        }

        Ok(())
    }
}

/// Split `<number> <value>` directive fields, ignoring trailing fields.
fn number_and_value<'a>(
    rest: &'a [u8],
    directive: &str,
    value_name: &str,
) -> Result<(u32, &'a str), Error> {
    let missing = || {
        Error::new(
            ErrorKind::Malformed,
            format!("{directive} requires a number and {value_name}"),
        )
    };

    let mut fields = ascii_text(rest, directive)?.split_whitespace();
    let number_text = fields.next().ok_or_else(missing)?;
    let number = number_text.parse().map_err(|_| {
        Error::new(
            ErrorKind::Malformed,
            format!("bad {directive} number: {number_text}"),
        )
    })?;
    let value = fields.next().ok_or_else(missing)?;

    Ok((number, value))
}

fn trim_ascii(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .unwrap_or(bytes.len());

    let end = bytes
        .iter()
        .rposition(|byte| !byte.is_ascii_whitespace())
        .map_or(start, |index| index + 1);

    &bytes[start..end]
}

fn ascii_text<'a>(bytes: &'a [u8], field: &str) -> Result<&'a str, Error> {
    if !bytes.is_ascii() {
        return Err(Error::new(
            ErrorKind::Malformed,
            format!("{field} must be ASCII"),
        ));
    }

    std::str::from_utf8(bytes)
        .map_err(|_| Error::new(ErrorKind::Malformed, format!("{field} must be ASCII")))
}

fn split_file(rest: &[u8]) -> Result<(PathBuf, Option<String>), Error> {
    let rest = trim_ascii(rest);

    let (name, type_bytes) = if let Some(stripped) = rest.strip_prefix(b"\"") {
        match stripped.iter().position(|byte| *byte == b'\"') {
            Some(end) => {
                let tail = trim_ascii(&stripped[end + 1..]);

                let split = tail
                    .iter()
                    .position(|byte| byte.is_ascii_whitespace())
                    .unwrap_or(tail.len());

                (&stripped[..end], (!tail.is_empty()).then(|| &tail[..split]))
            }

            None => (stripped, None),
        }
    } else {
        let split = rest
            .iter()
            .position(|byte| byte.is_ascii_whitespace())
            .unwrap_or(rest.len());

        (
            &rest[..split],
            (split < rest.len()).then(|| trim_ascii(&rest[split..])),
        )
    };

    let file_type = type_bytes
        .filter(|tail| !tail.is_empty())
        .map(|tail| ascii_text(tail, "FILE type").map(str::to_owned))
        .transpose()?;

    Ok((filename_path(name)?, file_type))
}

#[cfg(unix)]
fn filename_path(bytes: &[u8]) -> Result<PathBuf, Error> {
    Ok(PathBuf::from(std::ffi::OsString::from_vec(bytes.to_vec())))
}

#[cfg(not(unix))]
fn filename_path(bytes: &[u8]) -> Result<PathBuf, Error> {
    std::str::from_utf8(bytes).map(PathBuf::from).map_err(|_| {
        Error::new(
            ErrorKind::Malformed,
            "CUE media filename is not valid UTF-8 on this platform",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_track_directives() {
        let mut cue = String::from("FILE \"disc.bin\" BINARY\n");

        for number in 0..=MAX_TRACKS {
            cue.push_str(&format!(
                "TRACK {number:02} MODE1/2048\nINDEX 01 00:00:00\n"
            ));
        }

        let error = match CueSheet::parse(cue.as_bytes()) {
            Err(error) => error,
            Ok(_) => panic!("overlong CUE sheet unexpectedly parsed"),
        };

        assert_eq!(error.kind(), ErrorKind::LimitExceeded);
    }

    #[test]
    fn bounds_cue_bytes() {
        let bytes = vec![b' '; MAX_CUE_BYTES + 1];
        let error = match CueSheet::parse(&bytes) {
            Err(error) => error,
            Ok(_) => panic!("oversized CUE sheet unexpectedly parsed"),
        };

        assert_eq!(error.kind(), ErrorKind::LimitExceeded);
    }

    #[test]
    fn tolerates_unknown_modes_directives_and_bom() {
        let sheet = CueSheet::parse(
            b"\xEF\xBB\xBFFILE \"disc.bin\" BINARY\r\nTRACK 01 MODE1/2048\r\nINDEX 01 00:00:00\r\nFILE \"karaoke.bin\" BINARY\r\nTRACK 02 CDG\r\nARRANGER \"x\"\r\nINDEX 01 00:00:00\r\n",
        )
        .unwrap_or_else(|error| panic!("tolerant CUE sheet rejected: {error}"));

        assert!(matches!(
            sheet.files[0].tracks[0].mode,
            TrackMode::Mode1_2048
        ));
        assert!(
            matches!(&sheet.files[1].tracks[0].mode, TrackMode::Unknown(mode) if mode == "CDG")
        );
    }

    #[test]
    fn errors_name_lines_for_every_line_ending() {
        for (ending, expected, cue) in [
            (
                "CR",
                4,
                "REM x\rFILE \"a.bin\" BINARY\rTRACK 01 MODE1/2048\rINDEX 01 00:60:00\r",
            ),
            (
                "LF",
                4,
                "REM x\nFILE \"a.bin\" BINARY\nTRACK 01 MODE1/2048\nINDEX 01 00:60:00\n",
            ),
            (
                "CRLF",
                5,
                "REM x\r\n\r\nFILE \"a.bin\" BINARY\r\nTRACK 01 MODE1/2048\r\nINDEX 01 00:60:00\r\n",
            ),
            (
                "mixed",
                5,
                "REM x\r\rFILE \"a.bin\" BINARY\r\nTRACK 01 MODE1/2048\nINDEX 01 00:60:00",
            ),
        ] {
            let error = match CueSheet::parse(cue.as_bytes()) {
                Err(error) => error,
                Ok(_) => panic!("{ending}: bad INDEX time unexpectedly accepted"),
            };

            assert!(
                error
                    .to_string()
                    .starts_with(&format!("CUE line {expected}:")),
                "{ending}: {error}"
            );
        }
    }
}
