use std::fmt;

/// The category of a hashing failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// The operating system rejected an input or output operation.
    Io,
    /// The media structure is invalid.
    MalformedMedia,
    /// The media format is not supported.
    UnsupportedMedia,
    /// No supported platform could be identified.
    UnknownPlatform,
    /// More than one platform has valid detection evidence.
    AmbiguousPlatform,
    /// Content required by the selected hash algorithm is absent.
    MissingContent,
    /// Required content ends before its declared or selected extent.
    TruncatedContent,
    /// Media exceeded a bounded parser or hashing limit.
    LimitExceeded,
    /// A platform selector is not supported.
    InvalidPlatform,
}

/// An input, format, detection, or selected-content read failure.
#[derive(Debug)]
pub struct HashError {
    kind: ErrorKind,
    detail: Detail,
}

#[derive(Debug)]
enum Detail {
    Message(String),
    Io {
        context: String,
        source: std::io::Error,
    },
    Disc(disc_image::Error),
    Iso(iso9660::Error),
}

impl HashError {
    pub(crate) fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            detail: Detail::Message(message.into()),
        }
    }

    pub(crate) fn io(context: impl Into<String>, source: std::io::Error) -> Self {
        let kind = match source.kind() {
            std::io::ErrorKind::UnexpectedEof => ErrorKind::TruncatedContent,
            std::io::ErrorKind::InvalidData => ErrorKind::MalformedMedia,
            std::io::ErrorKind::FileTooLarge => ErrorKind::LimitExceeded,
            _ => ErrorKind::Io,
        };

        Self {
            kind,
            detail: Detail::Io {
                context: context.into(),
                source,
            },
        }
    }

    /// Returns the stable category for this failure.
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }
}

impl fmt::Display for HashError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.detail {
            Detail::Message(message) => f.write_str(message),
            Detail::Io { context, .. } => f.write_str(context),
            Detail::Disc(source) => source.fmt(f),
            Detail::Iso(source) => source.fmt(f),
        }
    }
}

impl std::error::Error for HashError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.detail {
            Detail::Message(_) => None,
            Detail::Io { source, .. } => Some(source),

            // The wrapped media error's message is already this error's
            // message; expose its cause directly so reports do not repeat it.
            Detail::Disc(source) => std::error::Error::source(source),
            Detail::Iso(source) => std::error::Error::source(source),
        }
    }
}

impl From<disc_image::Error> for HashError {
    fn from(source: disc_image::Error) -> Self {
        let kind = match source.kind() {
            disc_image::ErrorKind::Io => ErrorKind::Io,
            disc_image::ErrorKind::Malformed => ErrorKind::MalformedMedia,
            disc_image::ErrorKind::Unsupported => ErrorKind::UnsupportedMedia,
            disc_image::ErrorKind::Truncated => ErrorKind::TruncatedContent,
            disc_image::ErrorKind::LimitExceeded => ErrorKind::LimitExceeded,
        };

        Self {
            kind,
            detail: Detail::Disc(source),
        }
    }
}

impl From<iso9660::Error> for HashError {
    fn from(source: iso9660::Error) -> Self {
        let kind = match source.kind() {
            iso9660::ErrorKind::Io => ErrorKind::Io,
            iso9660::ErrorKind::Malformed => ErrorKind::MalformedMedia,
            iso9660::ErrorKind::Unsupported => ErrorKind::UnsupportedMedia,
            iso9660::ErrorKind::Truncated => ErrorKind::TruncatedContent,
            iso9660::ErrorKind::LimitExceeded => ErrorKind::LimitExceeded,
        };

        Self {
            kind,
            detail: Detail::Iso(source),
        }
    }
}
