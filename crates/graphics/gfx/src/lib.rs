// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Syrp 2D graphics, layer L3 (master plan §4.6 and §5.7): colours, fills, paths and the
//! `Graphics` front-end over the frozen [`syrp_gfx_api`] contract.
//!
//! - [`colour`]: [`ColourExt`], the behaviour of JUCE's `Colour` on the contract's
//!   [`syrp_gfx_api::Colour`], and [`ColourError`].
//! - `gradient`: [`ColourGradient`].
//! - `fill`: [`FillType`].
//! - [`path`]: [`PathExt`] and [`PathQuery`], building and measuring the contract's
//!   [`syrp_gfx_api::Path`].
//! - [`stroke`]: [`stroke_to_path`], the outline of a stroked path, with [`dashed`] and
//!   [`stroke_with_arrowheads`].
//! - [`graphics`]: [`Graphics`], the immediate-mode front-end that records a display list.
//! - [`colours`]: the named colours of JUCE's `Colours` namespace.
//!
//! ```
//! use syrp_gfx::{colours, ColourExt};
//! use syrp_gfx_api::Colour;
//! let c = colours::RED.with_alpha(0.5);
//! assert_eq!(c.to_string_hex(), "80ff0000");
//! assert_eq!(Colour::from_string("80ff0000")?, c);
//! # Ok::<(), syrp_gfx::ColourError>(())
//! ```

pub mod colour;
pub mod colours;
pub mod fill;
pub mod gradient;
pub mod graphics;
pub mod path;
pub mod stroke;

pub use colour::{ColourError, ColourExt, colour_from_name};
pub use fill::FillType;
pub use gradient::ColourGradient;
pub use graphics::{Graphics, GraphicsError, ScopedSaveState};
pub use path::{
    FlatSegment, NearestPoint, PathExt, PathFlattener, PathQuery, RectCorners,
    TOLERANCE_FOR_MEASUREMENT, TOLERANCE_FOR_TESTING,
};
pub use stroke::{Arrowhead, dashed, stroke_to_path, stroke_with_arrowheads};
