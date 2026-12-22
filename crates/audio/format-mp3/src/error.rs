// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! MP3 failures and their `SYRP-FORMAT-02xx` codes.

use std::fmt;

use syrp_error::{Diagnostic, ErrorCode};
use syrp_format_api::FormatError;

/// Why an MP3 stream could not be opened, read or created.
///
/// [`FormatError`] is a frozen contract enum that cannot carry codes of its own, so
/// [`From<Mp3Error>`](FormatError) converts each value into `InvalidData` or `Unsupported` with
/// the code at the start of the reason. The codes (`SYRP-FORMAT-0200` to `SYRP-FORMAT-0208`)
/// are catalogued in `errors/format.toml`.
///
/// ```
/// use syrp_error::Diagnostic;
/// use syrp_format_api::FormatError;
/// use syrp_format_mp3::Mp3Error;
/// let err = Mp3Error::ReadOnly;
/// assert_eq!(err.code().as_str(), "SYRP-FORMAT-0206");
/// let converted = FormatError::from(err);
/// assert!(converted.to_string().contains("SYRP-FORMAT-0206"));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Mp3Error {
    /// No valid Layer III frame was found (`SYRP-FORMAT-0200`).
    NoFrames,
    /// The stream uses a free-format bitrate (`SYRP-FORMAT-0201`).
    FreeFormat,
    /// The sample rate, MPEG version or channel mode changes mid-stream (`SYRP-FORMAT-0202`).
    ParametersChange,
    /// The stream is MPEG Layer I or II (`SYRP-FORMAT-0203`).
    UnsupportedLayer,
    /// The frame index would not fit in memory (`SYRP-FORMAT-0204`).
    TooLarge,
    /// A frame failed to decode (`SYRP-FORMAT-0205`).
    #[non_exhaustive]
    Decode {
        /// Index of the frame, counting audio frames from zero.
        frame: u64,
    },
    /// The format cannot write (`SYRP-FORMAT-0206`).
    ReadOnly,
    /// An ID3v2 tag is malformed (`SYRP-FORMAT-0207`).
    #[non_exhaustive]
    BadTag(&'static str),
    /// An ID3v2 tag uses a feature Syrp does not read (`SYRP-FORMAT-0208`).
    #[non_exhaustive]
    UnsupportedTag(&'static str),
}

impl fmt::Display for Mp3Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        let why = match self {
            Self::NoFrames => "no valid Layer III frame found".to_owned(),
            Self::FreeFormat => "free-format bitrate streams are not read".to_owned(),
            Self::ParametersChange => "sample rate or channel mode changes mid-stream".to_owned(),
            Self::UnsupportedLayer => "only Layer III is read, not Layer I or II".to_owned(),
            Self::TooLarge => "the frame index does not fit in memory".to_owned(),
            Self::Decode { frame } => format!("frame {frame} failed to decode"),
            Self::ReadOnly => "this format is read-only".to_owned(),
            Self::BadTag(what) => format!("malformed ID3v2 tag: {what}"),
            Self::UnsupportedTag(what) => format!("unsupported ID3v2 feature: {what}"),
        };
        write!(f, "{code}: MP3: {why}")
    }
}

impl std::error::Error for Mp3Error {}

impl Diagnostic for Mp3Error {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::NoFrames => "SYRP-FORMAT-0200",
            Self::FreeFormat => "SYRP-FORMAT-0201",
            Self::ParametersChange => "SYRP-FORMAT-0202",
            Self::UnsupportedLayer => "SYRP-FORMAT-0203",
            Self::TooLarge => "SYRP-FORMAT-0204",
            Self::Decode { .. } => "SYRP-FORMAT-0205",
            Self::ReadOnly => "SYRP-FORMAT-0206",
            Self::BadTag(_) => "SYRP-FORMAT-0207",
            Self::UnsupportedTag(_) => "SYRP-FORMAT-0208",
        })
    }
}

impl From<Mp3Error> for FormatError {
    fn from(e: Mp3Error) -> Self {
        let text = e.to_string();
        match e {
            Mp3Error::NoFrames | Mp3Error::Decode { .. } | Mp3Error::BadTag(_) => {
                Self::invalid_data(text)
            }
            _ => Self::unsupported(text),
        }
    }
}
