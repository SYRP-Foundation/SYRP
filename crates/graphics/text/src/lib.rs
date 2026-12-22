// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Fonts for Syrp (master plan §4.7 and §5.7).
//!
//! [`Typeface`] is a shared, immutable font face made from bytes or a file, with its names,
//! character map and advances. Outlines, variable axes and metrics follow in WP-3.1-04's next
//! increments.
//!
//! ```
//! use syrp_error::Diagnostic;
//! use syrp_text::Typeface;
//! let err = Typeface::from_bytes(b"not a font", 0).unwrap_err();
//! assert_eq!(err.code().as_str(), "SYRP-TEXT-0001");
//! ```

mod error;
mod typeface;
mod variation;

pub use error::TextError;
pub use typeface::{GlyphId, Typeface};
pub use variation::FontTag;
