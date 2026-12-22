// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The Syrp CPU renderer (master plan §4.6 and §5.7, ADR 0004).
//!
//! [`CpuRenderer`] plays a [`DisplayList`](syrp_gfx_api::DisplayList) into the pixel buffer of a
//! [`RenderTarget`](syrp_gfx_api::RenderTarget). It is the reference renderer: pixel goldens and
//! headless renders use it, so its default [`RenderMode`] gives the same bytes on every run.
//!
//! Handles are resolved by the renderer's own stores: put pixels into its [`ImageStore`], and give
//! it a [`GlyphOutlines`] for text.
//!
//! # Pixel layout
//! Eight-bit RGBA with **premultiplied** alpha, rows of `width * 4` bytes without padding, top
//! row first. Half-transparent pure red is therefore stored as `[128, 0, 0, 128]`:
//! ```
//! use syrp_geom::Rect;
//! use syrp_gfx_api::{Colour, DisplayList, RenderError, RenderTarget, Renderer};
//! use syrp_render_cpu::CpuRenderer;
//!
//! let mut list = DisplayList::new();
//! list.fill_rect(Rect::new(1, 0, 1, 1), Colour::from_rgba(255, 0, 0, 128));
//! let mut target = RenderTarget::with_pixels(2, 1, 1.0)?;
//! CpuRenderer::new().render(&list, &mut target)?;
//! assert_eq!(target.pixels().unwrap(), &[0, 0, 0, 0, 128, 0, 0, 128]);
//! # Ok::<(), RenderError>(())
//! ```

mod choices;
mod convert;
mod error;
mod glyphs;
#[cfg(feature = "golden")]
pub mod golden;
mod images;
mod lower;
mod renderer;

pub use choices::{ClipEdges, GradientSpace};
pub use error::CpuRenderError;
pub use glyphs::GlyphOutlines;
pub use images::ImageStore;
pub use renderer::{CpuRenderer, RenderMode, RenderStats};
