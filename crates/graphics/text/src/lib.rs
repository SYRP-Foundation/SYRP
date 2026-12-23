// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Fonts and shaped text for Syrp (master plan §4.7 and §5.7).
//!
//! - [`Typeface`]: a shared, immutable font face made from bytes or a file, with its character
//!   map, advances, unhinted outlines and variable axes ([`VariationAxis`], [`FontVariation`]);
//! - [`TypefaceMetrics`]: ascent, descent and line gap, chosen from the font's tables by a
//!   [`TypefaceMetricsKind`];
//! - [`FontCollection`]: the installed font families, or only the fonts an application brings,
//!   searched by family and style;
//! - [`Font`]: a typeface at a size, described by [`FontOptions`], and [`FontRegistry`], which
//!   gives fonts the handles that display lists draw with;
//! - [`FallbackResolver`]: which typeface draws which part of a text, when one font does not
//!   have every character;
//! - [`shape`]: a text as positioned glyphs ([`ShapedRun`]), with the font's ligatures, kerning
//!   and mark placement, and the [`FontFeature`]s its options ask for;
//! - [`ShapedParagraph`] and [`break_lines`]: text that mixes directions, in lines of a width,
//!   which [`Line::glyph_offsets`] places left, right, centred or justified;
//! - [`Font::string_width`]: how wide a text is;
//! - [`AttributedString`]: a text in several fonts and colours, and [`TextLayout`]: its glyphs,
//!   in lines of a width;
//! - [`GlyphArrangement`]: a list of placed glyphs to edit, draw, or turn into a path, which can
//!   fit a text into a rectangle;
//! - [`TextLayout::glyph_index_at`] and [`TextLayout::caret_position`]: what is under the mouse,
//!   and where the caret goes.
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

mod arrangement;
mod attributed;
mod bidi;
mod collection;
mod draw;
mod error;
mod fallback;
mod features;
mod fitting;
mod font;
mod hit;
mod layout;
mod lines;
mod metrics;
#[cfg(test)]
mod metrics_tests;
mod options;
mod registry;
mod shape;
mod style;
mod typeface;
mod variation;

pub use arrangement::{GlyphArrangement, PositionedGlyph};
pub use attributed::{AttributeRun, AttributedString, WordWrap};
pub use bidi::ShapedParagraph;
pub use collection::{DefaultFamily, FontCollection, FontMatch};
pub use error::TextError;
pub use fallback::FallbackResolver;
pub use features::FontFeature;
pub use font::Font;
pub use layout::{LayoutGlyph, LayoutLine, LayoutRun, TextLayout};
pub use lines::{Line, break_lines};
pub use metrics::{TypefaceMetrics, TypefaceMetricsKind};
pub use options::FontOptions;
pub use registry::FontRegistry;
pub use shape::{Direction, GlyphRun, Script, ShapedGlyph, ShapedRun, shape, try_shape};
pub use typeface::{GlyphId, Typeface};
pub use variation::{FontTag, FontVariation, VariationAxis};

/// Runs the examples of the cookbook page.
#[cfg(doctest)]
#[doc = include_str!("../../../../docs/cookbook/text-layout.md")]
struct Cookbook;
