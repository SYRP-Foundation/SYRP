// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Errors specific to the CPU renderer, on top of the contract's `RenderError`.

use std::fmt;

use syrp_error::{Diagnostic, ErrorCode};
use syrp_gfx_api::RenderError;

/// Why [`CpuRenderer::render_with_stats`](crate::CpuRenderer::render_with_stats) failed,
/// catalogued in `errors/gfx.toml`. The `Renderer` trait reports the variants this crate adds as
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
        }
    }
}

impl std::error::Error for CpuRenderError {}

impl Diagnostic for CpuRenderError {
    fn code(&self) -> ErrorCode {
        match self {
            Self::Render(e) => e.code(),
            Self::TargetTooLarge { .. } => ErrorCode::new("SYRP-GFX-0200"),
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
