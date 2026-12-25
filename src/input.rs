use std::borrow::Cow;
use std::collections::HashSet;
use std::fs::{File, Metadata};
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;

use crate::{ErrorKind, HashError};

/// Opens `path` and returns its handle with the metadata of the opened file.
pub(crate) fn open(path: &Path) -> Result<(File, Metadata), HashError> {
    let file = File::open(path)
        .map_err(|error| HashError::io(format!("cannot open input {}", path.display()), error))?;

    let metadata = file
        .metadata()
        .map_err(|error| HashError::io(format!("cannot stat input {}", path.display()), error))?;

    if metadata.is_dir() {
        return Err(HashError::new(
            ErrorKind::UnsupportedMedia,
            format!("input {} is a directory", path.display()),
        ));
    }

    Ok((file, metadata))
}

/// Match rcheevos' literal suffix, including filenames like `.m3u` and `.zip`
/// that `Path::extension` treats as extensionless.
pub(crate) fn literal_extension(path: &Path) -> Option<&[u8]> {
    let bytes = path.as_os_str().as_encoded_bytes();
    Some(&bytes[bytes.iter().rposition(|&byte| byte == b'.')? + 1..])
}

pub(crate) fn resolve_playlists(input: &Path) -> Result<Cow<'_, Path>, HashError> {
    let mut input = Cow::Borrowed(input);
    let mut visited = None;

    while literal_extension(&input).is_some_and(|ext| ext.eq_ignore_ascii_case(b"m3u")) {
        let canonical = input.canonicalize().map_err(|error| {
            HashError::io(format!("cannot open playlist {}", input.display()), error)
        })?;

        if !visited.get_or_insert_with(HashSet::new).insert(canonical) {
            return Err(HashError::new(
                ErrorKind::MalformedMedia,
                format!("playlist cycle at {}", input.display()),
            ));
        }

        input = Cow::Owned(first_playlist_disc(&input)?);
    }

    Ok(input)
}

fn first_playlist_disc(input: &Path) -> Result<PathBuf, HashError> {
    let mut file = File::open(input).map_err(|error| {
        HashError::io(format!("cannot open playlist {}", input.display()), error)
    })?;

    // Match rcheevos' 1023-byte scan window and C-string termination.
    let mut buffer = [0; 1023];

    let count = file.read(&mut buffer).map_err(|error| {
        HashError::io(format!("cannot read playlist {}", input.display()), error)
    })?;

    let contents = buffer[..count].split(|&byte| byte == 0).next().unwrap();

    for line in contents.split(|&byte| byte == b'\n') {
        if matches!(line.first(), Some(b'#' | b'\r')) {
            continue;
        }

        // Only trailing C whitespace is removed; leading spaces and quotes
        // belong to the filename, as in upstream's playlist reader.
        let end = line
            .iter()
            .rposition(|&byte| !matches!(byte, b' ' | b'\t'..=b'\r'))
            .map_or(0, |index| index + 1);

        let name = &line[..end];

        if name.is_empty() {
            continue;
        }

        let disc = playlist_filename(name)?;

        let absolute = matches!(name.first(), Some(b'/' | b'\\'))
            || name.get(1..3) == Some(b":\\")
            || name.windows(2).any(|pair| pair == b":/");

        return Ok(if absolute {
            disc.to_path_buf()
        } else {
            input.parent().unwrap_or_else(|| Path::new("")).join(disc)
        });
    }

    Err(HashError::new(
        ErrorKind::MissingContent,
        format!(
            "playlist {} has no disc entry in its first 1023 bytes",
            input.display()
        ),
    ))
}

#[cfg(unix)]
fn playlist_filename(bytes: &[u8]) -> Result<&Path, HashError> {
    Ok(Path::new(std::ffi::OsStr::from_bytes(bytes)))
}

#[cfg(not(unix))]
fn playlist_filename(bytes: &[u8]) -> Result<&Path, HashError> {
    std::str::from_utf8(bytes).map(Path::new).map_err(|_| {
        HashError::new(
            ErrorKind::MalformedMedia,
            "playlist disc filename is not valid UTF-8 on this platform",
        )
    })
}

pub(crate) fn probe_magic(file: &mut File, path: &Path) -> Result<[u8; 4], HashError> {
    file.rewind().map_err(|error| {
        HashError::io(
            format!("cannot seek input header of {}", path.display()),
            error,
        )
    })?;

    let mut magic = [0; 4];

    if let Err(error) = file.read_exact(&mut magic) {
        if error.kind() != std::io::ErrorKind::UnexpectedEof {
            return Err(HashError::io(
                format!("cannot read input header of {}", path.display()),
                error,
            ));
        }

        // `read_exact` leaves the buffer unspecified at EOF; a file shorter
        // than four bytes has no magic.
        magic = [0; 4];
    }

    if magic != *b"\0PBP"
        && path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("pbp"))
    {
        return Err(HashError::new(
            ErrorKind::MalformedMedia,
            format!(
                "{} has a .pbp extension but no \\0PBP magic at byte 0",
                path.display()
            ),
        ));
    }

    Ok(magic)
}
