// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`DrawableError`] and its `SYRP-DRAWABLE-*` codes (catalogued in `errors/drawable.toml`).

use core::fmt;

use syrp_error::{Diagnostic, ErrorCode};

/// Why a drawable could not be drawn in full, or read from an SVG document.
/// ```
/// use syrp_drawable::DrawableError;
/// use syrp_error::Diagnostic;
/// assert_eq!(DrawableError::UnusableTile.code().as_str(), "SYRP-DRAWABLE-0001");
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DrawableError {
    /// A shape is filled or stroked with a tiled image that has no tile size, or whose transform
    /// cannot be undone (`SYRP-DRAWABLE-0001`).
    UnusableTile,
    /// The data is not an SVG document that can be read (`SYRP-DRAWABLE-0002`).
    #[non_exhaustive]
    InvalidSvg {
        /// What is wrong with it.
        reason: String,
    },
    /// The document is over a limit that protects time and memory (`SYRP-DRAWABLE-0003`).
    #[non_exhaustive]
    SvgTooComplex {
        /// The limit.
        limit: &'static str,
    },
    /// The SVG file could not be read (`SYRP-DRAWABLE-0004`).
    #[non_exhaustive]
    SvgFile {
        /// The reason that the file system gave.
        reason: String,
    },
}

impl fmt::Display for DrawableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnusableTile => f.write_str(
                "a shape's tiled image fill has no tile size or a transform that cannot be undone",
            ),
            Self::InvalidSvg { reason } => write!(f, "cannot read the SVG document: {reason}"),
            Self::SvgTooComplex { limit } => write!(f, "the SVG document has more than {limit}"),
            Self::SvgFile { reason } => write!(f, "cannot read the SVG file: {reason}"),
        }
    }
}

impl std::error::Error for DrawableError {}

impl Diagnostic for DrawableError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::UnusableTile => "SYRP-DRAWABLE-0001",
            Self::InvalidSvg { .. } => "SYRP-DRAWABLE-0002",
            Self::SvgTooComplex { .. } => "SYRP-DRAWABLE-0003",
            Self::SvgFile { .. } => "SYRP-DRAWABLE-0004",
        })
    }
}
