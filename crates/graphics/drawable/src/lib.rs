// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Drawables for Syrp (master plan §4.6 and §5.2): pictures made of shapes and images, kept as a
//! tree of plain values that draws itself through a [`Graphics`](syrp_gfx::Graphics).
//!
//! - [`Drawable`]: one node, with a name, transform and opacity;
//! - its kinds: [`DrawableComposite`] (a group) and [`DrawablePath`];
//! - [`ShapeStyle`]: the fill and stroke of a shape.
//!
//! A drawable is not a user interface component and needs no message thread.
//!
//! ```
//! use syrp_drawable::{Drawable, DrawableComposite, DrawablePath, ShapeStyle};
//! use syrp_geom::{AffineTransform, Rect};
//! use syrp_gfx::{FillType, Graphics, PathExt, colours};
//! use syrp_gfx_api::{DisplayList, Path, Stroke};
//! let red = ShapeStyle::filled(FillType::from_colour(colours::RED))
//!     .with_stroke(Stroke::new(2.0), FillType::from_colour(colours::BLACK));
//! let mut square = Path::new();
//! square.add_rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
//! let icon = DrawableComposite::new().with_child(DrawablePath::new(square).with_style(red));
//! let icon = Drawable::from(icon).with_name("icon");
//! assert_eq!(icon.bounds(), Some(Rect::new(-1.0, -1.0, 12.0, 12.0)));
//!
//! let mut list = DisplayList::new();
//! let mut g = Graphics::new(&mut list, Rect::new(0, 0, 100, 100));
//! icon.draw(&mut g, &AffineTransform::translation(20.0, 20.0), 1.0)?;
//! # Ok::<(), syrp_drawable::DrawableError>(())
//! ```

mod error;
mod extent;
mod shape;
mod tree;

pub use error::DrawableError;
pub use shape::{DrawablePath, ShapeStyle};
pub use tree::{Drawable, DrawableComposite, DrawableKind};
