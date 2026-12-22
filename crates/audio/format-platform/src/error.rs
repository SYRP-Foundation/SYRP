// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The crate's own error codes (`errors/format.toml`, `SYRP-FORMAT-0400` onwards).

use std::fmt;
use std::io;

use syrp_error::{Diagnostic, ErrorCode};
use syrp_format_api::FormatError;

/// Why the operating system could not open or decode a file.
///
/// The [`AudioFormat`](syrp_format_api::AudioFormat) trait returns [`FormatError`]; converting
/// a `PlatformError` into one keeps this error's code and the OS status at the start of the
/// reason text. The readers' own `open` functions return the typed error.
///
/// ```
/// # #[cfg(any(target_os = "macos", target_os = "ios", windows))] mod example {
/// use syrp_error::Diagnostic;
/// use syrp_format_platform::PlatformError;
/// fn describe(e: &PlatformError) -> String {
///     format!("{}: {e} (OS status {:?})", e.code().as_str(), e.status())
/// }
/// # }
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub enum PlatformError {
    /// The stream failed under the OS decoder (`SYRP-FORMAT-0001`).
    Io(io::Error),
    /// The OS does not recognise the stream as an audio file (`SYRP-FORMAT-0400`).
    #[non_exhaustive]
    NotRecognised {
        /// The OS status code.
        status: i32,
    },
    /// An OS call failed on a file it had recognised (`SYRP-FORMAT-0401`).
    #[non_exhaustive]
    Os {
        /// The OS function that failed.
        call: &'static str,
        /// The OS status code.
        status: i32,
    },
    /// The OS can open the file, but this crate cannot represent it (`SYRP-FORMAT-0402`).
    #[non_exhaustive]
    Unsupported {
        /// What is not supported.
        reason: &'static str,
    },
    /// A size from the file needs more memory than could be reserved (`SYRP-FORMAT-0403`).
    OutOfMemory,
    /// The format only reads (`SYRP-FORMAT-0404`).
    ReadOnly,
    /// The decoder ran out of audio before the length the file declares (`SYRP-FORMAT-0405`).
    #[non_exhaustive]
    EndsEarly {
        /// The first frame that could not be decoded.
        frame: u64,
    },
    /// Media Foundation is not installed or did not start (`SYRP-FORMAT-0406`).
    #[non_exhaustive]
    Unavailable {
        /// The OS status code.
        status: i32,
    },
}

impl PlatformError {
    /// The OS status code, when an OS call reported one: an `OSStatus` on Apple systems, an
    /// `HRESULT` on Windows.
    ///
    /// ```
    /// # #[cfg(any(target_os = "macos", target_os = "ios", windows))] mod example {
    /// use syrp_format_platform::PlatformError;
    /// fn is_os_failure(e: &PlatformError) -> bool { e.status().is_some() }
    /// # }
    /// ```
    #[must_use]
    pub fn status(&self) -> Option<i32> {
        match self {
            Self::NotRecognised { status }
            | Self::Os { status, .. }
            | Self::Unavailable { status } => Some(*status),
            _ => None,
        }
    }
}

/// Shows a status in hexadecimal, and as four characters when all four are printable, which is
/// how Apple documents most of its audio status codes.
struct Status(i32);

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let bytes = self.0.to_be_bytes();
        write!(f, "{} / 0x{:08X}", self.0, self.0)?;
        if bytes.iter().all(|b| (0x20..0x7F).contains(b)) {
            write!(
                f,
                " / '{}'",
                bytes.map(char::from).iter().collect::<String>()
            )?;
        }
        Ok(())
    }
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "audio stream I/O failed: {e}"),
            Self::NotRecognised { status } => write!(
                f,
                "the operating system does not recognise this audio file (status {})",
                Status(*status)
            ),
            Self::Os { call, status } => write!(f, "{call} failed (status {})", Status(*status)),
            Self::Unsupported { reason } => write!(f, "cannot represent this file: {reason}"),
            Self::OutOfMemory => f.write_str("not enough memory for a size read from the file"),
            Self::ReadOnly => f.write_str("this format is read-only"),
            Self::EndsEarly { frame } => {
                write!(
                    f,
                    "the audio ends at frame {frame}, before its declared length"
                )
            }
            Self::Unavailable { status } => write!(
                f,
                "Media Foundation is not available (status {})",
                Status(*status)
            ),
        }
    }
}

impl std::error::Error for PlatformError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl Diagnostic for PlatformError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::Io(_) => "SYRP-FORMAT-0001",
            Self::NotRecognised { .. } => "SYRP-FORMAT-0400",
            Self::Os { .. } => "SYRP-FORMAT-0401",
            Self::Unsupported { .. } => "SYRP-FORMAT-0402",
            Self::OutOfMemory => "SYRP-FORMAT-0403",
            Self::ReadOnly => "SYRP-FORMAT-0404",
            Self::EndsEarly { .. } => "SYRP-FORMAT-0405",
            Self::Unavailable { .. } => "SYRP-FORMAT-0406",
        })
    }
}

impl From<PlatformError> for FormatError {
    fn from(e: PlatformError) -> Self {
        let reason = format!("{}: {e}", e.code().as_str());
        match e {
            PlatformError::Io(io) => FormatError::Io(io),
            PlatformError::Unsupported { .. }
            | PlatformError::ReadOnly
            | PlatformError::Unavailable { .. } => FormatError::unsupported(reason),
            _ => FormatError::invalid_data(reason),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b1_every_code_is_catalogued_in_this_crates_range_and_carries_the_status() {
        let catalogue = include_str!("../../../../errors/format.toml");
        let all = [
            PlatformError::NotRecognised {
                status: 0x7479_703F,
            },
            PlatformError::Os {
                call: "Call",
                status: -38,
            },
            PlatformError::Unsupported { reason: "x" },
            PlatformError::OutOfMemory,
            PlatformError::ReadOnly,
            PlatformError::EndsEarly { frame: 7 },
            PlatformError::Unavailable { status: -1 },
        ];
        for (i, e) in all.into_iter().enumerate() {
            let code = format!("SYRP-FORMAT-{:04}", 400 + i);
            assert_eq!(e.code().as_str(), code);
            assert!(catalogue.contains(&format!("code = \"{code}\"")), "{code}");
            assert_eq!(e.status().is_some(), [0, 1, 6].contains(&i));
            assert!(FormatError::from(e).to_string().contains(&code));
        }
        let typ = PlatformError::NotRecognised {
            status: 0x7479_703F,
        }
        .to_string();
        assert!(
            typ.contains("'typ?'") && typ.contains("0x7479703F"),
            "{typ}"
        );
        let hresult = PlatformError::Os {
            call: "Call",
            status: -1072875836,
        }
        .to_string();
        assert!(hresult.contains("0xC00D36C4"), "{hresult}");
    }

    #[test]
    fn b1_stream_errors_stay_io_errors() {
        let e = FormatError::from(PlatformError::Io(io::Error::other("unplugged")));
        assert!(matches!(e, FormatError::Io(_)));
        assert_eq!(e.code().as_str(), "SYRP-FORMAT-0001");
    }
}
