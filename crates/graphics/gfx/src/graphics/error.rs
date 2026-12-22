// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`GraphicsError`].

use core::fmt;

use syrp_error::{Diagnostic, ErrorCode};

/// Why a [`Graphics`](super::Graphics) call was refused. The context is unchanged by the call.
/// ```
/// use syrp_error::Diagnostic;
/// use syrp_gfx::{Graphics, GraphicsError};
/// let mut list = syrp_gfx_api::DisplayList::new();
/// let mut g = Graphics::new(&mut list, syrp_geom::Rect::new(0, 0, 9, 9));
/// let error = g.restore_state().unwrap_err();
/// assert_eq!(error, GraphicsError::NothingToRestore);
/// assert_eq!(error.code().as_str(), "SYRP-GFX-0150");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GraphicsError {
    /// `restore_state` without a matching `save_state`.
    NothingToRestore,
    /// `end_transparency_layer` without a matching `begin_transparency_layer`.
    NoLayerToEnd,
}

impl fmt::Display for GraphicsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NothingToRestore => "restore_state has no matching save_state",
            Self::NoLayerToEnd => "end_transparency_layer has no matching begin_transparency_layer",
        })
    }
}

impl std::error::Error for GraphicsError {}

impl Diagnostic for GraphicsError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::NothingToRestore => "SYRP-GFX-0150",
            Self::NoLayerToEnd => "SYRP-GFX-0151",
        })
    }
}
