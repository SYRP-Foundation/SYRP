// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The Ogg Vorbis codec's own error codes (`errors/format.toml`, `SYRP-FORMAT-0100` to `0149`).

use std::fmt;
use std::io;

use syrp_error::{Diagnostic, ErrorCode};
use syrp_format_api::FormatError;

/// Why an Ogg Vorbis stream could not be opened or decoded.
///
/// Converting an `OggError` into a [`FormatError`] keeps its code at the start of the reason
/// text (for example `"SYRP-FORMAT-0100: ..."`); [`FormatError::Io`] stays an I/O error.
///
/// ```
/// use syrp_error::Diagnostic;
/// use syrp_format_ogg::OggError;
/// let err = OggError::NotOggVorbis;
/// assert_eq!(err.code().as_str(), "SYRP-FORMAT-0100");
/// let generic = syrp_format_api::FormatError::from(err);
/// assert!(generic.to_string().contains("SYRP-FORMAT-0100"));
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub enum OggError {
    /// The stream failed (`SYRP-FORMAT-0001`).
    Io(io::Error),
    /// The input is not an Ogg stream that starts with a Vorbis identification header
    /// (`SYRP-FORMAT-0100`).
    NotOggVorbis,
    /// A page is malformed: bad capture pattern or version, or a checksum that does not match
    /// (`SYRP-FORMAT-0101`).
    BadPage,
    /// A page or packet runs past the end of the input (`SYRP-FORMAT-0102`).
    Truncated,
    /// One of the three Vorbis headers is invalid, or audio data shares a page with them
    /// (`SYRP-FORMAT-0103`).
    #[non_exhaustive]
    BadHeader {
        /// Which header or rule is wrong.
        reason: &'static str,
    },
    /// The stream uses something this crate does not decode (`SYRP-FORMAT-0104`).
    #[non_exhaustive]
    Unsupported {
        /// What is not supported.
        reason: &'static str,
    },
    /// The stream's length could not be found (`SYRP-FORMAT-0105`).
    NoLength,
    /// A page's granule position disagrees with the samples decoded before it
    /// (`SYRP-FORMAT-0106`).
    BadGranule,
    /// A page is missing: sequence numbers skip (`SYRP-FORMAT-0107`).
    LostPage,
    /// An audio packet could not be decoded (`SYRP-FORMAT-0108`).
    BadPacket,
    /// A size from the input needs more memory than could be reserved (`SYRP-FORMAT-0109`).
    OutOfMemory,
    /// The writer's quality index is not in the quality list (`SYRP-FORMAT-0110`).
    BadQuality,
    /// The Vorbis encoder or the output sink failed (`SYRP-FORMAT-0111`).
    Encode,
}

impl OggError {
    pub(crate) const fn header(reason: &'static str) -> Self {
        Self::BadHeader { reason }
    }

    pub(crate) const fn unsupported(reason: &'static str) -> Self {
        Self::Unsupported { reason }
    }
}

impl fmt::Display for OggError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "Ogg I/O failed: {e}"),
            Self::NotOggVorbis => f.write_str("not an Ogg Vorbis stream"),
            Self::BadPage => f.write_str("an Ogg page is malformed or fails its checksum"),
            Self::Truncated => f.write_str("a page or packet runs past the end of the input"),
            Self::BadHeader { reason } => write!(f, "bad Vorbis header: {reason}"),
            Self::Unsupported { reason } => write!(f, "{reason} is not supported"),
            Self::NoLength => f.write_str("the stream's length cannot be found"),
            Self::BadGranule => f.write_str("a granule position disagrees with the decoded audio"),
            Self::LostPage => f.write_str("a page is missing from the stream"),
            Self::BadPacket => f.write_str("an audio packet cannot be decoded"),
            Self::OutOfMemory => f.write_str("not enough memory for a size read from the file"),
            Self::BadQuality => f.write_str("the quality index is not in the quality list"),
            Self::Encode => f.write_str("the Vorbis encoder or its output failed"),
        }
    }
}

impl std::error::Error for OggError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for OggError {
    fn from(e: io::Error) -> Self {
        // A short read of the input is a truncation, not a device failure.
        if e.kind() == io::ErrorKind::UnexpectedEof {
            Self::Truncated
        } else {
            Self::Io(e)
        }
    }
}

impl Diagnostic for OggError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::Io(_) => "SYRP-FORMAT-0001",
            Self::NotOggVorbis => "SYRP-FORMAT-0100",
            Self::BadPage => "SYRP-FORMAT-0101",
            Self::Truncated => "SYRP-FORMAT-0102",
            Self::BadHeader { .. } => "SYRP-FORMAT-0103",
            Self::Unsupported { .. } => "SYRP-FORMAT-0104",
            Self::NoLength => "SYRP-FORMAT-0105",
            Self::BadGranule => "SYRP-FORMAT-0106",
            Self::LostPage => "SYRP-FORMAT-0107",
            Self::BadPacket => "SYRP-FORMAT-0108",
            Self::OutOfMemory => "SYRP-FORMAT-0109",
            Self::BadQuality => "SYRP-FORMAT-0110",
            Self::Encode => "SYRP-FORMAT-0111",
        })
    }
}

impl From<OggError> for FormatError {
    fn from(e: OggError) -> Self {
        let reason = format!("{}: {e}", e.code().as_str());
        match e {
            OggError::Io(io) => FormatError::Io(io),
            OggError::Unsupported { .. } | OggError::BadQuality => FormatError::unsupported(reason),
            _ => FormatError::invalid_data(reason),
        }
    }
}
