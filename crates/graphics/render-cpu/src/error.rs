// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Errors specific to the CPU renderer, on top of the contract's `RenderError`.

use std::fmt;

use syrp_error::{Diagnostic, ErrorCode};
use syrp_gfx_api::RenderError;

/// Why a render or [`ImageStore::insert`](crate::ImageStore::insert) failed, catalogued in `errors/gfx.toml`. The `Renderer` trait reports the variants this crate adds as
/// [`RenderError::Backend`], with the code at the start of the message.
/// ```
/// use syrp_error::Diagnostic;
/// use syrp_gfx_api::RenderError;
/// use syrp_render_cpu::CpuRenderError;
/// let e = CpuRenderError::from(RenderError::InvalidTarget);
/// assert_eq!(e.code().as_str(), "SYRP-GFX-0001");
/// assert_eq!(RenderError::from(e), RenderError::InvalidTarget);
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CpuRenderError {
    /// An error the drawing contract defines; it keeps its own code.
    Render(RenderError),
    /// A side of the target is longer than the backend can address (`SYRP-GFX-0200`).
    #[non_exhaustive]
    TargetTooLarge {
        /// The target's width in physical pixels.
        width: u32,
        /// The target's height in physical pixels.
        height: u32,
    },
    /// An image's pixel buffer does not fit its size (`SYRP-GFX-0201`).
    #[non_exhaustive]
    ImageSizeMismatch {
        /// The bytes the size needs: `width * height * 4`.
        expected: u64,
        /// The bytes given.
        actual: u64,
    },
    /// A side of an image is longer than the backend can address (`SYRP-GFX-0202`).
    #[non_exhaustive]
    ImageTooLarge {
        /// The image's width in pixels.
        width: u32,
        /// The image's height in pixels.
        height: u32,
    },
    /// An image's colours are not multiplied by its alpha (`SYRP-GFX-0203`).
    #[non_exhaustive]
    NotPremultiplied {
        /// The first pixel with a colour channel above its alpha, counted row by row.
        index: usize,
    },
}

impl fmt::Display for CpuRenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Render(e) => e.fmt(f),
            Self::TargetTooLarge { width, height } => write!(
                f,
                "a {width} x {height} target is too large: the CPU renderer's limit is {} pixels a side",
                crate::renderer::MAX_SIDE
            ),
            Self::ImageSizeMismatch { expected, actual } => write!(
                f,
                "the image's size needs {expected} bytes of RGBA, but {actual} were given"
            ),
            Self::ImageTooLarge { width, height } => write!(
                f,
                "a {width} x {height} image is too large: the limit is {} pixels a side",
                u16::MAX
            ),
            Self::NotPremultiplied { index } => write!(
                f,
                "pixel {index} of the image has a colour channel above its alpha"
            ),
        }
    }
}

impl std::error::Error for CpuRenderError {}

impl Diagnostic for CpuRenderError {
    fn code(&self) -> ErrorCode {
        match self {
            Self::Render(e) => e.code(),
            Self::TargetTooLarge { .. } => ErrorCode::new("SYRP-GFX-0200"),
            Self::ImageSizeMismatch { .. } => ErrorCode::new("SYRP-GFX-0201"),
            Self::ImageTooLarge { .. } => ErrorCode::new("SYRP-GFX-0202"),
            Self::NotPremultiplied { .. } => ErrorCode::new("SYRP-GFX-0203"),
        }
    }
}

impl From<RenderError> for CpuRenderError {
    fn from(e: RenderError) -> Self {
        Self::Render(e)
    }
}

impl From<CpuRenderError> for RenderError {
    fn from(e: CpuRenderError) -> Self {
        match e {
            CpuRenderError::Render(e) => e,
            other => RenderError::Backend(format!("{}: {other}", other.code())),
        }
    }
}
