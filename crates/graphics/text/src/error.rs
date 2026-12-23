// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`TextError`] and its `SYRP-TEXT-*` codes (catalogued in `errors/text.toml`).

use std::fmt;
use std::path::PathBuf;

use syrp_error::{Diagnostic, ErrorCode};

use crate::{FontTag, GlyphId};

/// Why a font could not be loaded or read, or a text not shaped or styled.
///
/// ```
/// use syrp_error::Diagnostic;
/// use syrp_text::{TextError, Typeface};
/// let err = Typeface::from_path("/no/such/font.ttf", 0).unwrap_err();
/// assert!(matches!(err, TextError::Unreadable { .. }));
/// assert_eq!(err.code().as_str(), "SYRP-TEXT-0003");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TextError {
    /// The bytes are not a usable font file (`SYRP-TEXT-0001`).
    #[non_exhaustive]
    Malformed {
        /// What was wrong with the data.
        reason: String,
    },
    /// The file has no face with this index (`SYRP-TEXT-0002`).
    #[non_exhaustive]
    FaceIndex {
        /// The index asked for.
        index: u32,
        /// How many faces the file has.
        count: u32,
    },
    /// The font file could not be read from disk (`SYRP-TEXT-0003`).
    #[non_exhaustive]
    Unreadable {
        /// The file asked for.
        path: PathBuf,
        /// The operating system's reason.
        reason: String,
    },
    /// The font has no table that every font must have (`SYRP-TEXT-0004`).
    #[non_exhaustive]
    MissingTable {
        /// The absent table.
        table: FontTag,
    },
    /// The glyph has an outline that could not be read (`SYRP-TEXT-0005`).
    #[non_exhaustive]
    BadOutline {
        /// The glyph asked for.
        glyph: GlyphId,
        /// What was wrong with the outline.
        reason: String,
    },
    /// The collection has no family with this name (`SYRP-TEXT-0006`).
    #[non_exhaustive]
    NoSuchFamily {
        /// The name asked for.
        family: String,
    },
    /// The shaper gave up on a part of a text (`SYRP-TEXT-0050`).
    #[non_exhaustive]
    ShapingFailed {
        /// Where the part starts, in bytes.
        start: usize,
        /// Where the part ends, in bytes.
        end: usize,
    },
    /// The range is not one of the text (`SYRP-TEXT-0100`).
    #[non_exhaustive]
    RangeOutOfBounds {
        /// Where the range starts, in bytes.
        start: usize,
        /// Where the range ends, in bytes.
        end: usize,
        /// How long the text is, in bytes.
        len: usize,
    },
}

impl fmt::Display for TextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed { reason } => write!(f, "malformed font data: {reason}"),
            Self::FaceIndex { index, count } => {
                write!(f, "no font face {index}: the file has {count} face(s)")
            }
            Self::Unreadable { path, reason } => {
                write!(f, "cannot read font file `{}`: {reason}", path.display())
            }
            Self::MissingTable { table } => write!(f, "the font has no `{table}` table"),
            Self::BadOutline { glyph, reason } => {
                write!(
                    f,
                    "cannot read the outline of glyph {}: {reason}",
                    glyph.to_u32()
                )
            }
            Self::NoSuchFamily { family } => write!(f, "there is no font family `{family}`"),
            Self::ShapingFailed { start, end } => {
                write!(f, "bytes {start} to {end} of the text could not be shaped")
            }
            Self::RangeOutOfBounds { start, end, len } => {
                write!(
                    f,
                    "there are no bytes {start} to {end} in a text of {len} bytes"
                )
            }
        }
    }
}

impl std::error::Error for TextError {}

impl Diagnostic for TextError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::Malformed { .. } => "SYRP-TEXT-0001",
            Self::FaceIndex { .. } => "SYRP-TEXT-0002",
            Self::Unreadable { .. } => "SYRP-TEXT-0003",
            Self::MissingTable { .. } => "SYRP-TEXT-0004",
            Self::BadOutline { .. } => "SYRP-TEXT-0005",
            Self::NoSuchFamily { .. } => "SYRP-TEXT-0006",
            Self::ShapingFailed { .. } => "SYRP-TEXT-0050",
            Self::RangeOutOfBounds { .. } => "SYRP-TEXT-0100",
        })
    }
}
