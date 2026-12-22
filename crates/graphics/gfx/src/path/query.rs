// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`PathQuery`]: measuring, hit testing and deriving new paths.

use syrp_geom::{AffineTransform, Justification, Line, Point, Rect};
use syrp_gfx_api::{FillRule, Path, PathView};

use super::flatten::{PathFlattener, TOLERANCE_FOR_MEASUREMENT, TOLERANCE_FOR_TESTING};
use super::segments::{self, Segment, subpaths};
use super::shapes;

/// The answer of [`PathQuery::nearest_point`].
/// ```
/// use syrp_geom::Point;
/// use syrp_gfx::PathQuery;
/// let mut p = syrp_gfx_api::Path::new();
/// p.line_to(10.0, 0.0);
/// let n = p.nearest_point(Point::new(4.0, 3.0)).unwrap();
/// assert_eq!((n.point(), n.distance_along()), (Point::new(4.0, 0.0), 4.0));
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NearestPoint {
    point: Point<f32>,
    along: f32,
}

impl NearestPoint {
    /// The point on the path.
    /// ```
    /// use syrp_gfx::PathQuery;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.line_to(10.0, 0.0);
    /// let end = syrp_geom::Point::new(10.0, 0.0);
    /// assert_eq!(p.nearest_point(syrp_geom::Point::new(99.0, 0.0)).unwrap().point(), end);
    /// ```
    pub fn point(self) -> Point<f32> {
        self.point
    }

    /// How far along the path the point is, from the start.
    /// ```
    /// use syrp_gfx::PathQuery;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.line_to(10.0, 0.0);
    /// let n = p.nearest_point(syrp_geom::Point::new(99.0, 0.0)).unwrap();
    /// assert_eq!(n.distance_along(), 10.0);
    /// ```
    pub fn distance_along(self) -> f32 {
        self.along
    }
}

/// Queries and derived paths, the behaviour of the reading half of JUCE's `Path`. Implemented
/// for [`Path`] and for the [`PathView`]s a display list hands back.
///
/// A tolerance is the largest distance between a curve and the lines that stand in for it, in
/// user units after the transform. One that is not above 0 means [`TOLERANCE_FOR_MEASUREMENT`].
/// ```
/// use syrp_geom::{Point, Rect};
/// use syrp_gfx::{PathExt, PathQuery, TOLERANCE_FOR_TESTING};
/// let mut p = syrp_gfx_api::Path::new();
/// p.add_ellipse(Rect::new(0.0, 0.0, 20.0, 20.0));
/// assert!(p.contains(Point::new(10.0, 10.0), TOLERANCE_FOR_TESTING));
/// assert!(!p.contains(Point::new(1.0, 1.0), TOLERANCE_FOR_TESTING));
/// ```
#[doc(alias = "Path")]
pub trait PathQuery {
    /// The path as a borrowed view; every other method is built on it.
    /// ```
    /// use syrp_gfx::PathQuery;
    /// assert!(syrp_gfx_api::Path::new().view().verbs().is_empty());
    /// ```
    fn view(&self) -> PathView<'_>;

    /// A copy with every point moved by `transform`, keeping the fill rule.
    /// ```
    /// use syrp_geom::{AffineTransform, Rect};
    /// use syrp_gfx::{PathExt, PathQuery};
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.add_rectangle(Rect::new(1.0, 1.0, 2.0, 2.0));
    /// let big = p.transformed(&AffineTransform::scale(2.0, 3.0));
    /// assert_eq!(big.bounds(), Some(Rect::new(2.0, 3.0, 4.0, 6.0)));
    /// ```
    fn transformed(&self, transform: &AffineTransform) -> Path {
        let mut out = Path::new();
        out.set_fill_rule(self.view().fill_rule());
        shapes::append(&mut out, self.view(), transform);
        out
    }

    /// The smallest rectangle around what the path draws: curves count by their extremes, not by
    /// their control points (the contract's `bounds` is the quick, conservative one). `None` for
    /// an empty path. NaN coordinates are skipped.
    /// ```
    /// use syrp_gfx::PathQuery;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.quad_to(5.0, 10.0, 10.0, 0.0);
    /// assert_eq!(p.tight_bounds().unwrap().height(), 5.0);
    /// assert_eq!(p.bounds().unwrap().height(), 10.0);
    /// ```
    fn tight_bounds(&self) -> Option<Rect<f32>> {
        tight_bounds(self.view())
    }

    /// The bounds of every point, control points included, after `transform`.
    /// ```
    /// use syrp_geom::{AffineTransform, Rect};
    /// use syrp_gfx::PathQuery;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.line_to(3.0, 4.0);
    /// let moved = p.bounds_transformed(&AffineTransform::translation(1.0, 0.0));
    /// assert_eq!(moved, Some(Rect::new(1.0, 0.0, 3.0, 4.0)));
    /// ```
    #[doc(alias = "getBoundsTransformed")]
    fn bounds_transformed(&self, transform: &AffineTransform) -> Option<Rect<f32>> {
        let mut b = Extent::default();
        for p in self.view().points() {
            b.add(transform.transform_point(p.cast()));
        }
        b.rect()
    }

    /// The transform that fits this path's [`tight_bounds`](PathQuery::tight_bounds) into
    /// `area`. With `preserve_proportions` both axes use the smaller scale and `justification`
    /// places the result; without it the path is stretched to fill the area. An axis along which
    /// the path has no size is not scaled. An empty path gives the identity.
    /// ```
    /// use syrp_geom::{Justification, Rect};
    /// use syrp_gfx::{PathExt, PathQuery};
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.add_rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    /// let area = Rect::new(0.0, 0.0, 40.0, 20.0);
    /// let t = p.transform_to_scale_to_fit(area, true, Justification::CENTRED);
    /// assert_eq!(p.bounds_transformed(&t), Some(Rect::new(10.0, 0.0, 20.0, 20.0)));
    /// ```
    #[doc(alias = "getTransformToScaleToFit")]
    fn transform_to_scale_to_fit(
        &self,
        area: Rect<f32>,
        preserve_proportions: bool,
        justification: Justification,
    ) -> AffineTransform {
        let Some(from) = self.tight_bounds() else {
            return AffineTransform::IDENTITY;
        };
        let (from, area): (Rect<f64>, Rect<f64>) = (from.cast(), area.cast());
        let ratio = |to: f64, size: f64| (size > 0.0).then(|| to / size);
        let sx = ratio(area.width(), from.width());
        let sy = ratio(area.height(), from.height());
        let (kx, ky) = if preserve_proportions {
            let k = match (sx, sy) {
                (Some(a), Some(b)) => a.min(b),
                (a, b) => a.or(b).unwrap_or(1.0),
            };
            (k, k)
        } else {
            (sx.unwrap_or(1.0), sy.unwrap_or(1.0))
        };
        let size = Rect::new(0.0, 0.0, from.width() * kx, from.height() * ky);
        let to = justification.applied_to_rect(size, area);
        AffineTransform::translation(-from.x(), -from.y())
            .followed_by(&AffineTransform::scale(kx, ky))
            .translated(to.x(), to.y())
    }

    /// The path as straight lines, moved by `transform`, each within `tolerance` of its curve.
    /// ```
    /// use syrp_geom::AffineTransform;
    /// use syrp_gfx::{PathQuery, TOLERANCE_FOR_MEASUREMENT};
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.line_to(1.0, 0.0);
    /// let double = AffineTransform::scale(2.0, 2.0);
    /// let line = p.flatten(&double, TOLERANCE_FOR_MEASUREMENT).next().unwrap();
    /// assert_eq!(line.end().x, 2.0);
    /// ```
    #[doc(alias = "PathFlatteningIterator")]
    fn flatten(&self, transform: &AffineTransform, tolerance: f32) -> PathFlattener<'_> {
        PathFlattener::new(self.view(), transform, tolerance)
    }

    /// The length of every line and curve, closing lines included, with no transform and
    /// [`TOLERANCE_FOR_MEASUREMENT`].
    /// ```
    /// use syrp_gfx::{PathExt, PathQuery};
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.add_rectangle(syrp_geom::Rect::new(0.0, 0.0, 3.0, 4.0));
    /// assert_eq!(p.length(), 14.0);
    /// ```
    #[doc(alias = "getLength")]
    fn length(&self) -> f32 {
        self.length_with(&AffineTransform::IDENTITY, TOLERANCE_FOR_MEASUREMENT)
    }

    /// The length after `transform`. For a circle the result is within `tolerance` of the true
    /// length; a path that turns through more than one full circle can be out by that much per
    /// turn.
    /// ```
    /// use syrp_geom::AffineTransform;
    /// use syrp_gfx::PathQuery;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.line_to(3.0, 4.0);
    /// assert_eq!(p.length_with(&AffineTransform::scale(2.0, 2.0), 0.1), 10.0);
    /// ```
    #[doc(alias = "getLength")]
    fn length_with(&self, transform: &AffineTransform, tolerance: f32) -> f32 {
        let lines = measured(self.view(), transform, tolerance);
        lines.map(|l| l.length()).sum::<f64>() as f32
    }

    /// The point `distance` along the path, with no transform and
    /// [`TOLERANCE_FOR_MEASUREMENT`]. A distance beyond either end gives that end; an empty path
    /// gives `None`.
    /// ```
    /// use syrp_geom::Point;
    /// use syrp_gfx::PathQuery;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.line_to(10.0, 0.0);
    /// assert_eq!(p.point_along(4.0), Some(Point::new(4.0, 0.0)));
    /// assert_eq!(p.point_along(99.0), Some(Point::new(10.0, 0.0)));
    /// ```
    #[doc(alias = "getPointAlongPath")]
    fn point_along(&self, distance: f32) -> Option<Point<f32>> {
        self.point_along_with(
            distance,
            &AffineTransform::IDENTITY,
            TOLERANCE_FOR_MEASUREMENT,
        )
    }

    /// The point `distance` along the path after `transform`.
    /// ```
    /// use syrp_geom::{AffineTransform, Point};
    /// use syrp_gfx::PathQuery;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.line_to(10.0, 0.0);
    /// let t = AffineTransform::scale(2.0, 2.0);
    /// assert_eq!(p.point_along_with(15.0, &t, 0.1), Some(Point::new(15.0, 0.0)));
    /// ```
    #[doc(alias = "getPointAlongPath")]
    fn point_along_with(
        &self,
        distance: f32,
        transform: &AffineTransform,
        tolerance: f32,
    ) -> Option<Point<f32>> {
        let first = transform.transform_point(*self.view().points().first()?);
        let mut left = f64::from(distance.max(0.0));
        let mut end = first;
        for line in measured(self.view(), transform, tolerance) {
            let len = line.length();
            if left < len {
                return Some(line.point_along(left).cast());
            }
            left -= len;
            end = line.end.cast();
        }
        Some(end)
    }

    /// The point on the path closest to `target`, with no transform and
    /// [`TOLERANCE_FOR_MEASUREMENT`]; the earliest one if several are as close. `None` for an
    /// empty path.
    /// ```
    /// use syrp_geom::Point;
    /// use syrp_gfx::PathQuery;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.line_to(0.0, 8.0);
    /// assert_eq!(p.nearest_point(Point::new(5.0, 2.0)).unwrap().distance_along(), 2.0);
    /// ```
    #[doc(alias = "getNearestPoint")]
    fn nearest_point(&self, target: Point<f32>) -> Option<NearestPoint> {
        self.nearest_point_with(
            target,
            &AffineTransform::IDENTITY,
            TOLERANCE_FOR_MEASUREMENT,
        )
    }

    /// The point on the path after `transform` that is closest to `target`.
    /// ```
    /// use syrp_geom::{AffineTransform, Point};
    /// use syrp_gfx::PathQuery;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.line_to(0.0, 8.0);
    /// let t = AffineTransform::scale(1.0, 0.5);
    /// let n = p.nearest_point_with(Point::new(0.0, 9.0), &t, 0.1).unwrap();
    /// assert_eq!(n.point(), Point::new(0.0, 4.0));
    /// ```
    #[doc(alias = "getNearestPoint")]
    fn nearest_point_with(
        &self,
        target: Point<f32>,
        transform: &AffineTransform,
        tolerance: f32,
    ) -> Option<NearestPoint> {
        nearest(self.view(), target.cast(), transform, tolerance)
    }

    /// True if `point` is inside the path under its fill rule. Open subpaths count as closed by
    /// a straight line, as they are when filled. The answer can be wrong for a point within
    /// `tolerance` of a curved edge.
    /// ```
    /// use syrp_geom::{Point, Rect};
    /// use syrp_gfx::{PathExt, PathQuery, TOLERANCE_FOR_TESTING};
    /// use syrp_gfx_api::{FillRule, Path};
    /// let mut p = Path::new();
    /// p.add_rectangle(Rect::new(0.0, 0.0, 9.0, 9.0));
    /// p.add_rectangle(Rect::new(3.0, 3.0, 3.0, 3.0));
    /// assert!(p.contains(Point::new(4.0, 4.0), TOLERANCE_FOR_TESTING));
    /// p.set_fill_rule(FillRule::EvenOdd);
    /// assert!(!p.contains(Point::new(4.0, 4.0), TOLERANCE_FOR_TESTING));
    /// ```
    fn contains(&self, point: Point<f32>, tolerance: f32) -> bool {
        contains(self.view(), point.cast(), tolerance)
    }

    /// True if `line` crosses or touches any line or curve of the path. Being inside the path
    /// does not count, and an open subpath has no closing line. A line lying exactly along a
    /// straight section only counts where it meets another one.
    /// ```
    /// use syrp_geom::{Line, Point, Rect};
    /// use syrp_gfx::{PathExt, PathQuery, TOLERANCE_FOR_TESTING};
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.add_rectangle(Rect::new(0.0, 0.0, 9.0, 9.0));
    /// let line = |x| Line::new(Point::new(3.0, 3.0), Point::new(x, 3.0));
    /// assert!(p.intersects_line(line(20.0), TOLERANCE_FOR_TESTING));
    /// assert!(!p.intersects_line(line(5.0), TOLERANCE_FOR_TESTING));
    /// ```
    #[doc(alias = "intersectsLine")]
    fn intersects_line(&self, line: Line<f32>, tolerance: f32) -> bool {
        let line = widen(line);
        self.flatten(&AffineTransform::IDENTITY, tolerance)
            .any(|s| widen(s.line()).intersection(&line).is_some())
    }

    /// Trims the ends of `line` that are outside the filled path, or inside it when
    /// `keep_outside` is true. Only the ends are cut: the result runs from the first to the last
    /// part worth keeping, so a line that leaves the wanted region and comes back is not split.
    /// `None` if no part is worth keeping.
    /// ```
    /// use syrp_geom::{Line, Point, Rect};
    /// use syrp_gfx::{PathExt, PathQuery};
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.add_rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    /// let line = Line::new(Point::new(5.0, 5.0), Point::new(25.0, 5.0));
    /// assert_eq!(p.clip_line_to_fill(line, false).unwrap().end, Point::new(10.0, 5.0));
    /// assert_eq!(p.clip_line_to_fill(line, true).unwrap().start, Point::new(10.0, 5.0));
    /// ```
    #[doc(alias = "getClippedLine")]
    fn clip_line_to_fill(&self, line: Line<f32>, keep_outside: bool) -> Option<Line<f32>> {
        clip_line(self.view(), line, keep_outside)
    }

    /// A copy in which every corner between two straight lines becomes an arc of `radius` that
    /// touches both. Where the lines are too short, the radius shrinks so that no arc uses more
    /// than half of a line. Corners next to a curve, and lines that fold straight back, are kept.
    /// ```
    /// use syrp_geom::Rect;
    /// use syrp_gfx::{PathExt, PathQuery};
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.add_rectangle(Rect::new(0.0, 0.0, 30.0, 20.0));
    /// let round = p.with_rounded_corners(4.0);
    /// assert_eq!(round.as_view().points()[0], syrp_geom::Point::new(0.0, 4.0));
    /// ```
    #[doc(alias = "createPathWithRoundedCorners")]
    fn with_rounded_corners(&self, radius: f32) -> Path {
        segments::with_rounded_corners(self.view(), radius)
    }

    /// A copy that draws the same outline backwards: the last subpath comes first and each runs
    /// the other way. A closed subpath keeps its starting point.
    /// ```
    /// use syrp_geom::Point;
    /// use syrp_gfx::PathQuery;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.line_to(1.0, 0.0);
    /// p.line_to(2.0, 5.0);
    /// assert_eq!(p.reversed().as_view().points()[0], Point::new(2.0, 5.0));
    /// ```
    fn reversed(&self) -> Path {
        segments::reversed(self.view())
    }
}

impl PathQuery for Path {
    fn view(&self) -> PathView<'_> {
        self.as_view()
    }
}

impl PathQuery for PathView<'_> {
    fn view(&self) -> PathView<'_> {
        *self
    }
}

fn widen(l: Line<f32>) -> Line<f64> {
    Line::new(l.start.cast(), l.end.cast())
}

/// The lines used for measuring. Along one full turn, chords within `e` of a circle are about
/// `2.1 e` too short in total, so the flattening error is kept to 0.4 of what was asked for.
fn measured<'a>(
    path: PathView<'a>,
    transform: &AffineTransform,
    tolerance: f32,
) -> impl Iterator<Item = Line<f64>> + use<'a> {
    let tolerance = if tolerance > 0.0 {
        tolerance
    } else {
        TOLERANCE_FOR_MEASUREMENT
    };
    PathFlattener::new(path, transform, tolerance * 0.4).map(|s| widen(s.line()))
}

fn nearest(
    path: PathView<'_>,
    target: Point<f64>,
    transform: &AffineTransform,
    tolerance: f32,
) -> Option<NearestPoint> {
    let first: Point<f64> = transform.transform_point(path.points().first()?.cast());
    let mut best = (f64::INFINITY, first, 0.0);
    let mut travelled = 0.0;
    for line in measured(path, transform, tolerance) {
        let (len, d, to) = (line.length(), line.end - line.start, target - line.start);
        let t = if len > 0.0 {
            ((d.x * to.x + d.y * to.y) / (len * len)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let p = line.start + d * t;
        let distance = p.distance_from(target);
        if distance < best.0 {
            best = (distance, p, travelled + len * t);
        }
        travelled += len;
    }
    Some(NearestPoint {
        point: best.1.cast(),
        along: best.2 as f32,
    })
}

/// Which way, if at all, the line from `a` to `b` passes the ray from `p` towards +x. An edge
/// owns its upper end only, so a ray through a shared corner is counted once.
fn crossing(a: Point<f64>, b: Point<f64>, p: Point<f64>) -> i32 {
    if (a.y <= p.y) == (b.y <= p.y) {
        return 0;
    }
    let side = (b.x - a.x) * (p.y - a.y) - (p.x - a.x) * (b.y - a.y);
    if b.y > a.y {
        i32::from(side > 0.0)
    } else {
        -i32::from(side < 0.0)
    }
}

fn contains(path: PathView<'_>, p: Point<f64>, tolerance: f32) -> bool {
    let (mut winding, mut start) = (0, Point::new(0.0, 0.0));
    for s in PathFlattener::new(path, &AffineTransform::IDENTITY, tolerance) {
        let line = widen(s.line());
        if s.index_in_sub_path() == 0 {
            start = line.start;
        }
        winding += crossing(line.start, line.end, p);
        if s.is_last_in_sub_path() && !s.closes_sub_path() {
            winding += crossing(line.end, start, p);
        }
    }
    match path.fill_rule() {
        FillRule::NonZero => winding != 0,
        FillRule::EvenOdd => winding % 2 != 0,
    }
}

fn clip_line(path: PathView<'_>, line: Line<f32>, keep_outside: bool) -> Option<Line<f32>> {
    let wide = widen(line);
    let len = wide.length();
    let wanted = |p: Point<f64>| contains(path, p, TOLERANCE_FOR_TESTING) != keep_outside;
    if len <= 0.0 {
        return wanted(wide.start).then_some(line);
    }
    // Where the line meets the outline, as proportions of its length.
    let mut cuts = vec![0.0, 1.0];
    let mut meet = |edge: Line<f64>| {
        let hit = wide.intersection(&edge);
        cuts.extend(hit.map(|p| wide.start.distance_from(p) / len));
    };
    let mut start = Point::new(0.0, 0.0);
    for s in PathFlattener::new(path, &AffineTransform::IDENTITY, TOLERANCE_FOR_TESTING) {
        let edge = widen(s.line());
        if s.index_in_sub_path() == 0 {
            start = edge.start;
        }
        meet(edge);
        if s.is_last_in_sub_path() && !s.closes_sub_path() {
            meet(Line::new(edge.end, start));
        }
    }
    cuts.sort_by(f64::total_cmp);
    // Pieces shorter than this are rounding noise at a corner.
    let kept = |w: &[f64]| {
        w[1] - w[0] > 1e-9 && wanted(wide.point_along_proportionally((w[0] + w[1]) * 0.5))
    };
    let from = cuts.windows(2).find(|w| kept(w))?[0];
    let to = cuts.windows(2).rev().find(|w| kept(w))?[1];
    // An untouched end keeps its exact value.
    let at = |t: f64, end: Point<f32>, whole: f64| {
        if t == whole {
            end
        } else {
            wide.point_along_proportionally(t).cast()
        }
    };
    Some(Line::new(at(from, line.start, 0.0), at(to, line.end, 1.0)))
}

/// A bounding box that skips points with a NaN.
#[derive(Default)]
struct Extent(Option<[f64; 4]>);

impl Extent {
    fn add(&mut self, p: Point<f64>) {
        if p.x.is_nan() || p.y.is_nan() {
            return;
        }
        let [l, t, r, b] = self.0.unwrap_or([p.x, p.y, p.x, p.y]);
        self.0 = Some([l.min(p.x), t.min(p.y), r.max(p.x), b.max(p.y)]);
    }

    fn rect(&self) -> Option<Rect<f32>> {
        let [l, t, r, b] = self.0?;
        Some(Rect::from_ltrb(l as f32, t as f32, r as f32, b as f32))
    }
}

/// The roots of `a t^2 + b t + c` strictly between 0 and 1. Missing ones are NaN.
fn roots(a: f64, b: f64, c: f64) -> [f64; 2] {
    let disc = (b * b - 4.0 * a * c).max(0.0).sqrt();
    // Adding numbers of the same sign avoids cancellation; the other root follows from c / a.
    let q = -0.5 * (b + disc.copysign(b));
    [q / a, c / q].map(|t| if t > 0.0 && t < 1.0 { t } else { f64::NAN })
}

fn tight_bounds(path: PathView<'_>) -> Option<Rect<f32>> {
    let mut extent = Extent::default();
    for sub in subpaths(path) {
        extent.add(sub.start);
        let mut from = sub.start;
        for s in &sub.segments {
            let axes = |f: fn(Point<f64>) -> f64| match *s {
                Segment::Line(_) => [f64::NAN; 2],
                Segment::Quad(c, e) => {
                    let (d0, d1) = (f(c) - f(from), f(e) - f(c));
                    roots(0.0, d1 - d0, d0)
                }
                Segment::Cubic(a, b, e) => {
                    let (d0, d1, d2) = (f(a) - f(from), f(b) - f(a), f(e) - f(b));
                    roots(d0 - 2.0 * d1 + d2, 2.0 * (d1 - d0), d0)
                }
            };
            for t in axes(|p| p.x).into_iter().chain(axes(|p| p.y)) {
                extent.add(s.point_at(from, t));
            }
            extent.add(s.end());
            from = s.end();
        }
    }
    extent.rect()
}
