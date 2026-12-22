// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`DrawableError`] and its `SYRP-DRAWABLE-*` codes (catalogued in `errors/drawable.toml`).

use core::fmt;

use syrp_error::{Diagnostic, ErrorCode};

/// Why a drawable could not be drawn in full.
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
}

impl fmt::Display for DrawableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnusableTile => f.write_str(
                "a shape's tiled image fill has no tile size or a transform that cannot be undone",
            ),
        }
    }
}

impl std::error::Error for DrawableError {}

impl Diagnostic for DrawableError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::UnusableTile => "SYRP-DRAWABLE-0001",
        })
    }
}
