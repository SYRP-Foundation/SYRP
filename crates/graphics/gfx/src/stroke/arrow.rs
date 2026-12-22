// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`stroke_with_arrowheads`]: a stroke whose open ends carry arrowheads.

use syrp_geom::{AffineTransform, Point};
use syrp_gfx_api::{Cap, Path, PathView, StrokeRef};

use super::dash::Track;
use super::outline::Pen;
use super::stroke_view;
use crate::path::segments::{Segment, SubPath, subpaths, unit};
use crate::path::{PathExt, PathQuery};

type P = Point<f64>;

/// The size of an arrowhead: `width` across the path and `length` along it.
/// ```
/// use syrp_gfx::Arrowhead;
/// let head = Arrowhead::new(8.0, 12.0);
/// assert_eq!((head.width(), head.length()), (8.0, 12.0));
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Arrowhead {
    width: f32,
    length: f32,
}

impl Arrowhead {
    /// No arrowhead: that end of the path gets the stroke's own cap.
    pub const NONE: Self = Arrowhead {
        width: 0.0,
        length: 0.0,
    };

    /// An arrowhead of the given size. Negative and NaN sizes become 0, and a head with either
    /// size 0 or infinite is not drawn.
    /// ```
    /// assert_eq!(syrp_gfx::Arrowhead::new(-1.0, f32::NAN), syrp_gfx::Arrowhead::NONE);
    /// ```
    pub fn new(width: f32, length: f32) -> Self {
        // `max` turns NaN into 0, and adding 0 turns -0 into 0.
        Arrowhead {
            width: width.max(0.0) + 0.0,
            length: length.max(0.0) + 0.0,
        }
    }

    /// The size across the path.
    /// ```
    /// assert_eq!(syrp_gfx::Arrowhead::new(8.0, 12.0).width(), 8.0);
    /// ```
    pub fn width(self) -> f32 {
        self.width
    }

    /// The size along the path.
    /// ```
    /// assert_eq!(syrp_gfx::Arrowhead::new(8.0, 12.0).length(), 12.0);
    /// ```
    pub fn length(self) -> f32 {
        self.length
    }

    fn is_drawn(self) -> bool {
        let usable = |size: f32| size > 0.0 && size.is_finite();
        usable(self.width) && usable(self.length)
    }
}

/// The outline of `path` drawn with `stroke`, like [`stroke_to_path`](super::stroke_to_path),
/// with arrowheads at the start and end of every open subpath.
///
/// The tip of a head is the end point of the subpath, its base is centred on the path `length`
/// back from there, and the stroke stops at the base. Heads that are together longer than the
/// subpath shrink in length to share it. Closed subpaths have no ends and get no heads.
/// ```
/// use syrp_geom::{AffineTransform, Point, Rect};
/// use syrp_gfx::{Arrowhead, stroke_with_arrowheads};
/// use syrp_gfx_api::{Path, Stroke};
/// let mut line = Path::new();
/// line.line_to(40.0, 0.0);
/// let head = Arrowhead::new(10.0, 12.0);
/// let id = AffineTransform::IDENTITY;
/// let arrow = stroke_with_arrowheads(&line, &Stroke::new(2.0), Arrowhead::NONE, head, &id, 0.1);
/// assert_eq!(arrow.bounds(), Some(Rect::new(0.0, -5.0, 40.0, 10.0)));
/// assert!(arrow.as_view().points().contains(&Point::new(28.0, 5.0)));
/// ```
#[doc(alias = "createStrokeWithArrowheads")]
pub fn stroke_with_arrowheads<'p, 's>(
    path: impl Into<PathView<'p>>,
    stroke: impl Into<StrokeRef<'s>>,
    start: Arrowhead,
    end: Arrowhead,
    transform: &AffineTransform,
    tolerance: f32,
) -> Path {
    let stroke = stroke.into();
    let moved = path.into().transformed(transform);
    let half = f64::from(stroke.width()) * 0.5;
    let (mut shafts, mut heads) = (Path::new(), Path::new());
    for sub in subpaths(moved.as_view()) {
        let track = Track::new(&sub, tolerance);
        if sub.closed || track.length <= 0.0 {
            sub.record(&mut shafts);
            continue;
        }
        let size = |h: Arrowhead| {
            if h.is_drawn() {
                f64::from(h.length)
            } else {
                0.0
            }
        };
        let (a, b) = (size(start), size(end));
        let shrink = (track.length / (a + b)).min(1.0);
        let (from, to) = if a + b > 0.0 {
            (a * shrink, track.length - b * shrink)
        } else {
            (0.0, track.length)
        };
        let shaft = track.cut(from, to.max(from));
        if let Some(shaft) = &shaft {
            if to - from > track.length * 1e-9 {
                shaft.record(&mut shafts);
            }
            if start.is_drawn() {
                head(
                    &mut heads,
                    &shaft.clone().reversed(),
                    sub.start,
                    start,
                    half,
                );
            }
            if end.is_drawn() {
                head(&mut heads, shaft, sub.end(), end, half);
            }
        }
    }
    let mut pen = Pen::new(stroke, tolerance);
    if start.is_drawn() {
        pen.start_cap = Cap::Butt;
    }
    if end.is_drawn() {
        pen.end_cap = Cap::Butt;
    }
    let mut out = Path::new();
    stroke_view(
        shafts.as_view(),
        stroke,
        pen,
        &AffineTransform::IDENTITY,
        tolerance,
        &mut out,
    );
    out.add_path(&heads, &AffineTransform::IDENTITY);
    out
}

/// Adds the head at the end of `shaft`, from there to `tip`, wound like the stroke's outline.
fn head(out: &mut Path, shaft: &SubPath, tip: P, size: Arrowhead, half: f64) {
    let base = shaft.end();
    let Some((dir, _)) = unit(tip - base) else {
        return;
    };
    let right = |dir: P| Point::new(-dir.y, dir.x);
    let across = right(dir) * (f64::from(size.width) * 0.5);
    out.add_triangle((base - across).cast(), tip.cast(), (base + across).cast());

    // On a curve the shaft ends at a slight angle to the base; fill the gap between them.
    let from = |i: usize| {
        if i == 0 {
            shaft.start
        } else {
            shaft.segments[i - 1].end()
        }
    };
    let tangent = (0..shaft.segments.len())
        .rev()
        .find_map(|i| Segment::tangents(shaft.segments[i], from(i)))
        .map_or(dir, |t| t.1);
    let turned = tangent.x * dir.y - tangent.y * dir.x;
    if turned.abs() > 1e-6 && half > 0.0 {
        let (a, b) = (right(tangent) * half, right(dir) * half);
        // Clockwise from the shaft's edge to the base on the outer side of the turn.
        let (p, q) = if turned > 0.0 { (-a, -b) } else { (b, a) };
        out.add_triangle(base.cast(), (base + p).cast(), (base + q).cast());
    }
}
