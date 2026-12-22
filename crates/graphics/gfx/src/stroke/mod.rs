// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Turning a stroked path into the outline of its stroke: [`stroke_to_path`],
//! [`stroke_with_arrowheads`] and [`dashed`].

mod arrow;
mod dash;
mod outline;

use syrp_geom::AffineTransform;
use syrp_gfx_api::{Path, PathView, StrokeRef};

pub use arrow::{Arrowhead, stroke_with_arrowheads};
pub(crate) use dash::Pattern;
pub use dash::dashed;
use outline::Pen;

/// The outline of `path` drawn with `stroke`: filling the result under its (non-zero) fill rule
/// paints what the stroke covers.
///
/// `transform` moves the points of `path` before they are stroked, so the stroke keeps its own
/// width whatever the scale. `tolerance` is the largest distance between the outline and the
/// exact one, in units after the transform; one that is not above 0 means
/// [`TOLERANCE_FOR_MEASUREMENT`](crate::TOLERANCE_FOR_MEASUREMENT).
///
/// - Joins: `Miter` extends the outer edges to a point unless that point is further from the
///   corner than `miter_limit` times half the width, in which case the corner is bevelled;
///   `Round` adds an arc around the corner; `Bevel` cuts it with a straight line.
/// - Caps: `Butt` ends exactly at the end point, `Square` half a width further on, and `Round`
///   adds a half circle. A closed subpath has joins all the way round and no caps.
/// - A subpath that is drawn but has no length gives a dot with `Round` (a circle) and `Square`
///   (an upright square) caps, and nothing with `Butt`. One that is only a starting point, and
///   a stroke of width 0, give nothing.
/// - Dashes are cut first, by the rules of [`dashed`], and each is stroked with the caps above.
/// - A cusp inside a curve is rounded, whatever the join.
///
/// The outline can overlap itself on the inside of a corner. The overlaps are always inside the
/// stroke, so they never show when it is filled.
/// ```
/// use syrp_geom::{AffineTransform, Point, Rect};
/// use syrp_gfx::{PathQuery, stroke_to_path};
/// use syrp_gfx_api::{Cap, Path, Stroke};
/// let mut line = Path::new();
/// line.move_to(10.0, 10.0);
/// line.line_to(30.0, 10.0);
/// let stroke = Stroke::new(4.0).with_cap(Cap::Square);
/// let outline = stroke_to_path(&line, &stroke, &AffineTransform::IDENTITY, 0.1);
/// assert_eq!(outline.bounds(), Some(Rect::new(8.0, 8.0, 24.0, 4.0)));
/// assert!(outline.contains(Point::new(20.0, 11.0), 0.1));
/// ```
#[doc(alias = "PathStrokeType")]
#[doc(alias = "StrokeOptions")]
#[doc(alias = "createStrokedPath")]
pub fn stroke_to_path<'p, 's>(
    path: impl Into<PathView<'p>>,
    stroke: impl Into<StrokeRef<'s>>,
    transform: &AffineTransform,
    tolerance: f32,
) -> Path {
    let stroke = stroke.into();
    let mut out = Path::new();
    let pen = Pen::new(stroke, tolerance);
    stroke_view(path.into(), stroke, pen, transform, tolerance, &mut out);
    out
}

/// Strokes `path` with `pen` after cutting it into the dashes of `stroke`, if it has any.
fn stroke_view(
    path: PathView<'_>,
    stroke: StrokeRef<'_>,
    mut pen: Pen,
    transform: &AffineTransform,
    tolerance: f32,
    out: &mut Path,
) {
    if stroke.dashes().iter().any(|d| *d > 0.0) {
        // Every dash has the stroke's own caps.
        (pen.start_cap, pen.end_cap) = (stroke.cap(), stroke.cap());
        let (lengths, offset) = (stroke.dashes(), stroke.dash_offset());
        let dashes = dashed(path, lengths, offset, transform, tolerance);
        pen.stroke(dashes.as_view(), &AffineTransform::IDENTITY, out);
    } else {
        pen.stroke(path, transform, out);
    }
}
