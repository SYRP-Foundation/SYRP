// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The Ogg Opus codec's own error codes (`errors/format.toml`, `SYRP-FORMAT-0300` onwards).

use std::fmt;
use std::io;

use syrp_error::{Diagnostic, ErrorCode};
use syrp_format_api::FormatError;

/// Why an Ogg Opus stream could not be opened or decoded.
///
/// `FormatError` is frozen, so converting an `OpusError` into one keeps this error's code at the
/// start of the reason text (for example `"SYRP-FORMAT-0300: ..."`).
///
/// ```
/// use syrp_error::Diagnostic;
/// use syrp_format_opus::OpusError;
/// let err = OpusError::NotOpus;
/// assert_eq!(err.code().as_str(), "SYRP-FORMAT-0300");
/// let generic = syrp_format_api::FormatError::from(err);
/// assert!(generic.to_string().contains("SYRP-FORMAT-0300"));
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub enum OpusError {
    /// The stream failed (`SYRP-FORMAT-0001`).
    Io(io::Error),
    /// The input is not an Ogg stream whose first packet is `OpusHead` (`SYRP-FORMAT-0300`).
    NotOpus,
    /// The `OpusHead` packet holds impossible values (`SYRP-FORMAT-0301`).
    #[non_exhaustive]
    BadHead {
        /// Which value is wrong.
        reason: &'static str,
    },
    /// The stream needs a feature this crate does not decode (`SYRP-FORMAT-0302`).
    #[non_exhaustive]
    Unsupported {
        /// What is not supported.
        reason: &'static str,
    },
    /// An Ogg page or the stream's page structure is damaged (`SYRP-FORMAT-0303`).
    #[non_exhaustive]
    BadPages {
        /// What is wrong.
        reason: &'static str,
    },
    /// An audio packet is empty, malformed or rejected by libopus (`SYRP-FORMAT-0304`).
    #[non_exhaustive]
    BadPacket {
        /// What is wrong.
        reason: &'static str,
    },
    /// A size from the input needs more memory than could be reserved (`SYRP-FORMAT-0305`).
    OutOfMemory,
    /// The `OpusTags` packet's counts or lengths do not fit it (`SYRP-FORMAT-0306`).
    #[non_exhaustive]
    BadTags {
        /// What is wrong.
        reason: &'static str,
    },
    /// libopus failed to encode (`SYRP-FORMAT-0307`).
    #[non_exhaustive]
    Encode {
        /// What failed.
        reason: &'static str,
    },
}

impl fmt::Display for OpusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "Ogg Opus I/O failed: {e}"),
            Self::NotOpus => f.write_str("not an Ogg stream that starts with an OpusHead packet"),
            Self::BadHead { reason } => write!(f, "bad OpusHead: {reason}"),
            Self::Unsupported { reason } => write!(f, "Opus stream not supported: {reason}"),
            Self::BadPages { reason } => write!(f, "bad Ogg pages: {reason}"),
            Self::BadPacket { reason } => write!(f, "bad Opus packet: {reason}"),
            Self::OutOfMemory => f.write_str("not enough memory for a size read from the file"),
            Self::BadTags { reason } => write!(f, "bad OpusTags: {reason}"),
            Self::Encode { reason } => write!(f, "Opus encoder: {reason}"),
        }
    }
}

impl std::error::Error for OpusError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for OpusError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl Diagnostic for OpusError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::Io(_) => "SYRP-FORMAT-0001",
            Self::NotOpus => "SYRP-FORMAT-0300",
            Self::BadHead { .. } => "SYRP-FORMAT-0301",
            Self::Unsupported { .. } => "SYRP-FORMAT-0302",
            Self::BadPages { .. } => "SYRP-FORMAT-0303",
            Self::BadPacket { .. } => "SYRP-FORMAT-0304",
            Self::OutOfMemory => "SYRP-FORMAT-0305",
            Self::BadTags { .. } => "SYRP-FORMAT-0306",
            Self::Encode { .. } => "SYRP-FORMAT-0307",
        })
    }
}

impl From<OpusError> for FormatError {
    fn from(e: OpusError) -> Self {
        let reason = format!("{}: {e}", e.code().as_str());
        match e {
            OpusError::Io(io) => FormatError::Io(io),
            OpusError::Unsupported { .. } | OpusError::Encode { .. } => {
                FormatError::unsupported(reason)
            }
            _ => FormatError::invalid_data(reason),
        }
    }
}

/// Reserves exactly `n` elements, or fails with [`OpusError::OutOfMemory`].
pub(crate) fn alloc<T>(n: usize) -> Result<Vec<T>, OpusError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| OpusError::OutOfMemory)?;
    Ok(v)
}
