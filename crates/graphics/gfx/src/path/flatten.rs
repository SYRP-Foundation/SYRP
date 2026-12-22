// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`PathFlattener`]: a path as straight line segments, produced lazily.

use core::iter::FusedIterator;

use syrp_geom::{AffineTransform, Line, Point};
use syrp_gfx_api::{PathVerb, PathView};

use super::segments::Segment;

/// The default flattening error for hit tests such as
/// [`contains`](super::PathQuery::contains), in user units. JUCE's documentation names this
/// constant but not its value; a quarter of a unit is Syrp's choice.
#[doc(alias = "defaultToleranceForTesting")]
pub const TOLERANCE_FOR_TESTING: f32 = 0.25;

/// The default error for [`flatten`](super::PathQuery::flatten) and for measuring, in user
/// units. JUCE's documentation names this constant but not its value; a tenth of a unit is
/// Syrp's choice.
#[doc(alias = "defaultToleranceForMeasurement")]
pub const TOLERANCE_FOR_MEASUREMENT: f32 = 0.1;

/// No curve is cut into more lines than this, whatever the tolerance.
const MAX_LINES_PER_CURVE: u32 = 16_384;

/// One straight section of a flattened path.
/// ```
/// use syrp_geom::{AffineTransform, Point};
/// use syrp_gfx::PathQuery;
/// let mut p = syrp_gfx_api::Path::new();
/// p.line_to(4.0, 0.0);
/// p.line_to(4.0, 3.0);
/// p.close();
/// let segments: Vec<_> = p.flatten(&AffineTransform::IDENTITY, 0.1).collect();
/// assert_eq!(segments.len(), 3);
/// assert_eq!(segments[1].start(), Point::new(4.0, 0.0));
/// assert!(segments[2].closes_sub_path() && segments[2].is_last_in_sub_path());
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlatSegment {
    start: Point<f32>,
    end: Point<f32>,
    index: u32,
    closes: bool,
    last: bool,
    in_curve: bool,
}

impl FlatSegment {
    /// True if the curve this segment belongs to goes on after it.
    pub(crate) fn ends_inside_curve(self) -> bool {
        self.in_curve
    }

    /// Where the segment starts.
    /// ```
    /// use syrp_gfx::PathQuery;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.line_to(1.0, 2.0);
    /// let s = p.flatten(&Default::default(), 0.1).next().unwrap();
    /// assert_eq!(s.start(), syrp_geom::Point::new(0.0, 0.0));
    /// ```
    pub fn start(self) -> Point<f32> {
        self.start
    }

    /// Where the segment ends.
    /// ```
    /// use syrp_gfx::PathQuery;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.line_to(1.0, 2.0);
    /// let s = p.flatten(&Default::default(), 0.1).next().unwrap();
    /// assert_eq!(s.end(), syrp_geom::Point::new(1.0, 2.0));
    /// ```
    pub fn end(self) -> Point<f32> {
        self.end
    }

    /// The segment as a [`Line`].
    /// ```
    /// use syrp_gfx::PathQuery;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.line_to(3.0, 4.0);
    /// let s = p.flatten(&Default::default(), 0.1).next().unwrap();
    /// assert_eq!(s.line().length(), 5.0);
    /// ```
    pub fn line(self) -> Line<f32> {
        Line::new(self.start, self.end)
    }

    /// The segment's position within its subpath, from 0.
    /// ```
    /// use syrp_gfx::PathQuery;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.line_to(3.0, 4.0);
    /// p.line_to(3.0, 9.0);
    /// assert_eq!(p.flatten(&Default::default(), 0.1).last().unwrap().index_in_sub_path(), 1);
    /// ```
    #[doc(alias = "subPathIndex")]
    pub fn index_in_sub_path(self) -> u32 {
        self.index
    }

    /// True for the segment that joins the end of a closed subpath back to its start.
    /// ```
    /// use syrp_gfx::PathQuery;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.line_to(3.0, 4.0);
    /// assert!(!p.flatten(&Default::default(), 0.1).last().unwrap().closes_sub_path());
    /// ```
    #[doc(alias = "closesSubPath")]
    pub fn closes_sub_path(self) -> bool {
        self.closes
    }

    /// True for the last segment of its subpath, open or closed.
    /// ```
    /// use syrp_gfx::PathQuery;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.line_to(3.0, 4.0);
    /// assert!(p.flatten(&Default::default(), 0.1).last().unwrap().is_last_in_sub_path());
    /// ```
    #[doc(alias = "isLastInSubpath")]
    pub fn is_last_in_sub_path(self) -> bool {
        self.last
    }
}

/// The curve being cut up: its polynomial in power form and how far along it we are.
#[derive(Clone, Copy, Debug)]
struct Curve {
    /// `p(t) = c[0] + c[1] t + c[2] t^2 + c[3] t^3`.
    c: [Point<f64>; 4],
    end: Point<f64>,
    done: u32,
    count: u32,
}

/// Iterates a path as [`FlatSegment`]s, made by
/// [`PathQuery::flatten`](super::PathQuery::flatten). It allocates nothing.
///
/// A closed subpath always ends with a segment whose `closes_sub_path` is true, even when that
/// segment has no length. A subpath that is only a starting point yields nothing.
/// ```
/// use syrp_geom::{AffineTransform, Rect};
/// use syrp_gfx::{PathExt, PathQuery};
/// let mut p = syrp_gfx_api::Path::new();
/// p.add_ellipse(Rect::new(0.0, 0.0, 100.0, 100.0));
/// let coarse = p.flatten(&AffineTransform::IDENTITY, 2.0).count();
/// let fine = p.flatten(&AffineTransform::IDENTITY, 0.01).count();
/// assert!(coarse < fine);
/// ```
#[doc(alias = "PathFlatteningIterator")]
#[derive(Clone, Debug)]
pub struct PathFlattener<'a> {
    verbs: &'a [PathVerb],
    points: &'a [Point<f32>],
    transform: AffineTransform,
    tolerance: f64,
    at: Point<f64>,
    start: Point<f64>,
    index: u32,
    curve: Option<Curve>,
}

impl<'a> PathFlattener<'a> {
    pub(crate) fn new(path: PathView<'a>, transform: &AffineTransform, tolerance: f32) -> Self {
        let usable = tolerance > 0.0;
        PathFlattener {
            verbs: path.verbs(),
            points: path.points(),
            transform: *transform,
            tolerance: f64::from(if usable {
                tolerance
            } else {
                TOLERANCE_FOR_MEASUREMENT
            }),
            at: Point::new(0.0, 0.0),
            start: Point::new(0.0, 0.0),
            index: 0,
            curve: None,
        }
    }

    fn take_point(&mut self) -> Point<f64> {
        let (first, rest) = self.points.split_first().expect("a verb has its points");
        self.points = rest;
        self.transform.transform_point(first.cast())
    }

    fn emit(&mut self, end: Point<f64>, closes: bool, in_curve: bool) -> FlatSegment {
        let segment = FlatSegment {
            start: self.at.cast(),
            end: end.cast(),
            index: self.index,
            closes,
            in_curve,
            last: closes
                || (!in_curve && matches!(self.verbs.first(), None | Some(PathVerb::MoveTo))),
        };
        self.at = end;
        self.index += 1;
        segment
    }

    fn step_curve(&mut self, mut curve: Curve) -> FlatSegment {
        curve.done += 1;
        let more = curve.done < curve.count;
        let end = if more {
            let t = f64::from(curve.done) / f64::from(curve.count);
            let [a, b, c, d] = curve.c;
            a + (b + (c + d * t) * t) * t
        } else {
            curve.end
        };
        self.curve = more.then_some(curve);
        self.emit(end, false, more)
    }
}

/// How many equal steps of `t` keep the lines within `tolerance` of `segment`.
///
/// Cutting a degree-`n` curve into `k` steps leaves an error of at most `n (n - 1) m / (8 k^2)`,
/// where `m` is the largest second difference of its control points.
pub(crate) fn line_count(from: Point<f64>, segment: Segment, tolerance: f64) -> u32 {
    let second = |a: Point<f64>, b: Point<f64>, c: Point<f64>| length(a - b * 2.0 + c);
    let bend = match segment {
        Segment::Line(_) => return 1,
        Segment::Quad(c, end) => 2.0 * second(from, c, end),
        Segment::Cubic(a, b, end) => 6.0 * second(from, a, b).max(second(a, b, end)),
    };
    // A NaN becomes 0 in the cast, then 1.
    ((bend / (8.0 * tolerance)).sqrt().ceil() as u32).clamp(1, MAX_LINES_PER_CURVE)
}

fn length(p: Point<f64>) -> f64 {
    p.x.hypot(p.y)
}

impl Iterator for PathFlattener<'_> {
    type Item = FlatSegment;

    fn next(&mut self) -> Option<FlatSegment> {
        if let Some(curve) = self.curve {
            return Some(self.step_curve(curve));
        }
        loop {
            let (verb, rest) = self.verbs.split_first()?;
            self.verbs = rest;
            let from = self.at;
            let zero = Point::new(0.0, 0.0);
            let curve = match verb {
                PathVerb::MoveTo => {
                    self.at = self.take_point();
                    self.start = self.at;
                    self.index = 0;
                    continue;
                }
                PathVerb::LineTo => {
                    let end = self.take_point();
                    return Some(self.emit(end, false, false));
                }
                PathVerb::Close => return Some(self.emit(self.start, true, false)),
                PathVerb::QuadTo => {
                    let (c, end) = (self.take_point(), self.take_point());
                    let bend = from - c * 2.0 + end;
                    Curve {
                        c: [from, (c - from) * 2.0, bend, zero],
                        end,
                        done: 0,
                        count: line_count(from, Segment::Quad(c, end), self.tolerance),
                    }
                }
                PathVerb::CubicTo => {
                    let (c1, c2) = (self.take_point(), self.take_point());
                    let end = self.take_point();
                    let (d1, d2) = (from - c1 * 2.0 + c2, c1 - c2 * 2.0 + end);
                    Curve {
                        c: [from, (c1 - from) * 3.0, d1 * 3.0, d2 - d1],
                        end,
                        done: 0,
                        count: line_count(from, Segment::Cubic(c1, c2, end), self.tolerance),
                    }
                }
            };
            return Some(self.step_curve(curve));
        }
    }
}

impl FusedIterator for PathFlattener<'_> {}
