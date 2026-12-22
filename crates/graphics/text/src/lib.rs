// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Fonts for Syrp (master plan §4.7 and §5.7).
//!
//! - [`Typeface`]: a shared, immutable font face made from bytes or a file, with its character
//!   map, advances, unhinted outlines and variable axes ([`VariationAxis`], [`FontVariation`]);
//! - [`TypefaceMetrics`]: ascent, descent and line gap, chosen from the font's tables by a
//!   [`TypefaceMetricsKind`].
//!
//! Tables and outlines are read with `skrifa`, so every renderer that asks a [`Typeface`] for
//! an outline gets the same path.
//!
//! ```
//! use syrp_error::Diagnostic;
//! use syrp_text::Typeface;
//! let err = Typeface::from_bytes(b"not a font", 0).unwrap_err();
//! assert_eq!(err.code().as_str(), "SYRP-TEXT-0001");
//! ```

mod error;
mod metrics;
#[cfg(test)]
mod metrics_tests;
mod typeface;
mod variation;

pub use error::TextError;
pub use metrics::{TypefaceMetrics, TypefaceMetricsKind};
pub use typeface::{GlyphId, Typeface};
pub use variation::{FontTag, FontVariation, VariationAxis};
