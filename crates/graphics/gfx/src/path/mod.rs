// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Path building and queries over the contract's [`Path`] storage: [`PathExt`] builds and moves
//! a path, [`PathQuery`] measures it and derives new ones, [`PathFlattener`] cuts it into lines.
//!
//! Every closed shape here winds clockwise on screen (y grows downwards), so overlapping shapes
//! merge under the non-zero fill rule. Curves are recorded as cubic Béziers, one per 45 degrees
//! or less of arc, which keeps the radial error below 0.0005 % of the radius.

mod flatten;
mod query;
pub(crate) mod segments;
pub(crate) mod shapes;

use core::ops::BitOr;

use syrp_geom::{AffineTransform, Coord, Justification, Line, Point, Rect};
use syrp_gfx_api::{Path, PathView};

pub(crate) use flatten::line_count;
pub use flatten::{FlatSegment, PathFlattener, TOLERANCE_FOR_MEASUREMENT, TOLERANCE_FOR_TESTING};
pub use query::{NearestPoint, PathQuery};

/// Which corners of a rectangle are rounded, for
/// [`add_rounded_rectangle_corners`](PathExt::add_rounded_rectangle_corners). Combine with `|`.
/// ```
/// use syrp_gfx::RectCorners as C;
/// let top = C::TOP_LEFT | C::TOP_RIGHT;
/// assert!(top.contains(C::TOP_LEFT) && !top.contains(C::BOTTOM_LEFT));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RectCorners(u8);

impl RectCorners {
    /// No corner.
    pub const NONE: Self = RectCorners(0);
    /// The top-left corner.
    pub const TOP_LEFT: Self = RectCorners(1);
    /// The top-right corner.
    pub const TOP_RIGHT: Self = RectCorners(2);
    /// The bottom-left corner.
    pub const BOTTOM_LEFT: Self = RectCorners(4);
    /// The bottom-right corner.
    pub const BOTTOM_RIGHT: Self = RectCorners(8);
    /// All four corners.
    pub const ALL: Self = RectCorners(15);

    /// True if every corner in `other` is in `self`.
    /// ```
    /// use syrp_gfx::RectCorners;
    /// assert!(RectCorners::ALL.contains(RectCorners::BOTTOM_RIGHT));
    /// ```
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

impl BitOr for RectCorners {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        RectCorners(self.0 | rhs.0)
    }
}

/// Shape building on [`Path`], the behaviour of JUCE's `Path::add...` methods.
///
/// Angles are in radians, clockwise from 12 o'clock. Every shape starts a new subpath and leaves
/// any open subpath open; only [`add_arc`](PathExt::add_arc) and
/// [`add_centred_arc`](PathExt::add_centred_arc) can continue the current one. A shape with a
/// NaN or infinite angle adds nothing.
/// ```
/// use syrp_geom::Rect;
/// use syrp_gfx::PathExt;
/// use syrp_gfx_api::Path;
/// let mut p = Path::new();
/// p.add_rectangle(Rect::new(0, 0, 20, 10));
/// p.add_ellipse(Rect::new(5.0, 2.0, 6.0, 6.0));
/// assert_eq!(p.bounds(), Some(Rect::new(0.0, 0.0, 20.0, 10.0)));
/// ```
#[doc(alias = "Path")]
pub trait PathExt {
    /// Adds a closed rectangle, starting at its top-left corner.
    /// ```
    /// use syrp_gfx::PathExt;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.add_rectangle(syrp_geom::Rect::new(1.0, 2.0, 3.0, 4.0));
    /// assert_eq!(p.as_view().points().len(), 4);
    /// ```
    #[doc(alias = "addRectangle")]
    fn add_rectangle<T: Coord>(&mut self, rect: Rect<T>);

    /// Adds a closed rectangle whose corners are quarter circles of radius `corner_size`,
    /// limited to half the width and half the height. A size that is not above 0 gives a plain
    /// rectangle.
    /// ```
    /// use syrp_gfx::PathExt;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.add_rounded_rectangle(syrp_geom::Rect::new(0.0, 0.0, 30.0, 20.0), 4.0);
    /// assert_eq!(p.bounds().unwrap().width(), 30.0);
    /// ```
    #[doc(alias = "addRoundedRectangle")]
    fn add_rounded_rectangle<T: Coord>(&mut self, rect: Rect<T>, corner_size: f32) {
        self.add_rounded_rectangle_corners(rect, corner_size, corner_size, RectCorners::ALL);
    }

    /// Adds a closed rectangle whose chosen corners are quarter ellipses `corner_width` by
    /// `corner_height`, each limited to half the side; the other corners stay square.
    /// ```
    /// use syrp_gfx::{PathExt, RectCorners};
    /// let mut p = syrp_gfx_api::Path::new();
    /// let r = syrp_geom::Rect::new(0.0, 0.0, 30.0, 20.0);
    /// p.add_rounded_rectangle_corners(r, 6.0, 4.0, RectCorners::TOP_LEFT);
    /// assert!(p.as_view().points().contains(&syrp_geom::Point::new(30.0, 0.0)));
    /// ```
    #[doc(alias = "addRoundedRectangle")]
    fn add_rounded_rectangle_corners<T: Coord>(
        &mut self,
        rect: Rect<T>,
        corner_width: f32,
        corner_height: f32,
        corners: RectCorners,
    );

    /// Adds a closed ellipse that fits `area`, starting at 12 o'clock.
    /// ```
    /// use syrp_gfx::PathExt;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.add_ellipse(syrp_geom::Rect::new(0.0, 0.0, 10.0, 6.0));
    /// assert_eq!(p.as_view().points()[0], syrp_geom::Point::new(5.0, 0.0));
    /// ```
    #[doc(alias = "addEllipse")]
    fn add_ellipse<T: Coord>(&mut self, area: Rect<T>);

    /// Adds an open elliptical arc centred on `centre`, with the ellipse turned clockwise by
    /// `rotation`. It runs clockwise when `to > from`, otherwise anticlockwise.
    ///
    /// With `start_new_sub_path` the arc starts a new subpath; without it, a straight line first
    /// joins the current position to the start of the arc (on an empty path there is no current
    /// position, so the arc just starts there). A sweep above one turn is reduced to between one
    /// and two turns, which covers the same points and ends at the same place.
    ///
    /// Each cubic spans at most 45 degrees. The largest radial error is below 0.0005 % of the
    /// radius, before rounding to `f32`.
    /// ```
    /// use std::f32::consts::PI;
    /// use syrp_geom::Point;
    /// use syrp_gfx::PathExt;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.add_centred_arc(Point::new(0.0, 0.0), 10.0, 10.0, 0.0, 0.0, PI, true);
    /// let pts = p.as_view().points();
    /// assert_eq!(pts[0], Point::new(0.0, -10.0));
    /// assert!((pts[pts.len() - 1].y - 10.0).abs() < 1e-4);
    /// ```
    #[doc(alias = "addCentredArc")]
    #[allow(clippy::too_many_arguments)] // the parameters JUCE documents for this call
    fn add_centred_arc(
        &mut self,
        centre: Point<f32>,
        radius_x: f32,
        radius_y: f32,
        rotation: f32,
        from: f32,
        to: f32,
        start_new_sub_path: bool,
    );

    /// Adds an open arc of the ellipse that fits `area`. The rules are those of
    /// [`add_centred_arc`](PathExt::add_centred_arc).
    /// ```
    /// use std::f32::consts::PI;
    /// use syrp_gfx::PathExt;
    /// // From 9 o'clock over 12 o'clock to 3 o'clock.
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.add_arc(syrp_geom::Rect::new(0.0, 0.0, 10.0, 10.0), 1.5 * PI, 2.5 * PI, true);
    /// assert!(p.bounds().unwrap().bottom() < 5.001);
    /// ```
    #[doc(alias = "addArc")]
    fn add_arc<T: Coord>(&mut self, area: Rect<T>, from: f32, to: f32, start_new_sub_path: bool);

    /// Adds a closed pie segment of the ellipse that fits `area`. With `inner_proportion` above
    /// 0 it is a band around a hollow ellipse of that size relative to the outer one. A sweep of
    /// one turn or more gives the whole ellipse or ring, without a seam.
    /// ```
    /// use syrp_gfx::PathExt;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.add_pie_segment(syrp_geom::Rect::new(0.0, 0.0, 10.0, 10.0), 0.0, 1.0, 0.0);
    /// assert!(p.as_view().points().contains(&syrp_geom::Point::new(5.0, 5.0)));
    /// ```
    #[doc(alias = "addPieSegment")]
    fn add_pie_segment<T: Coord>(
        &mut self,
        area: Rect<T>,
        from: f32,
        to: f32,
        inner_proportion: f32,
    );

    /// Adds a closed triangle with its corners in the order given.
    /// ```
    /// use syrp_geom::Point;
    /// use syrp_gfx::PathExt;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.add_triangle(Point::new(0.0, 0.0), Point::new(4.0, 0.0), Point::new(2.0, 3.0));
    /// assert_eq!(p.as_view().verbs().len(), 4);
    /// ```
    #[doc(alias = "addTriangle")]
    fn add_triangle(&mut self, p1: Point<f32>, p2: Point<f32>, p3: Point<f32>);

    /// Adds a closed four-sided shape with its corners in the order given.
    /// ```
    /// use syrp_geom::Point;
    /// use syrp_gfx::PathExt;
    /// let p = |x, y| Point::new(x, y);
    /// let mut path = syrp_gfx_api::Path::new();
    /// path.add_quadrilateral(p(0.0, 0.0), p(4.0, 1.0), p(5.0, 5.0), p(-1.0, 4.0));
    /// assert_eq!(path.as_view().verbs().len(), 5);
    /// ```
    #[doc(alias = "addQuadrilateral")]
    fn add_quadrilateral(&mut self, p1: Point<f32>, p2: Point<f32>, p3: Point<f32>, p4: Point<f32>);

    /// Adds a closed regular polygon with its first corner at `start_angle`. Fewer than two
    /// sides adds nothing.
    /// ```
    /// use syrp_geom::Point;
    /// use syrp_gfx::PathExt;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.add_polygon(Point::new(0.0, 0.0), 6, 10.0, 0.0);
    /// assert_eq!(p.as_view().points()[0], Point::new(0.0, -10.0));
    /// ```
    #[doc(alias = "addPolygon")]
    fn add_polygon(&mut self, centre: Point<f32>, sides: usize, radius: f32, start_angle: f32);

    /// Adds a closed star whose first outer point is at `start_angle`; an inner corner lies
    /// halfway between neighbouring points. Fewer than two points adds nothing.
    /// ```
    /// use syrp_geom::Point;
    /// use syrp_gfx::PathExt;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.add_star(Point::new(0.0, 0.0), 5, 4.0, 10.0, 0.0);
    /// assert_eq!(p.as_view().points().len(), 10);
    /// ```
    #[doc(alias = "addStar")]
    fn add_star(
        &mut self,
        centre: Point<f32>,
        points: usize,
        inner_radius: f32,
        outer_radius: f32,
        start_angle: f32,
    );

    /// Adds a closed arrow along `line`, with its tip at the line's end. A head longer than the
    /// line is shortened to it. A line with no length adds nothing.
    /// ```
    /// use syrp_geom::{Line, Point};
    /// use syrp_gfx::PathExt;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.add_arrow(Line::new(Point::new(0.0, 0.0), Point::new(20.0, 0.0)), 2.0, 8.0, 6.0);
    /// assert!(p.as_view().points().contains(&Point::new(20.0, 0.0)));
    /// assert_eq!(p.bounds().unwrap().height(), 8.0);
    /// ```
    #[doc(alias = "addArrow")]
    fn add_arrow(&mut self, line: Line<f32>, thickness: f32, head_width: f32, head_length: f32);

    /// Adds `line` as a closed rectangle `thickness` wide, centred on the line. A line with no
    /// length adds nothing.
    /// ```
    /// use syrp_geom::{Line, Point};
    /// use syrp_gfx::PathExt;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.add_line_segment(Line::new(Point::new(0.0, 0.0), Point::new(9.0, 0.0)), 2.0);
    /// assert_eq!(p.bounds().unwrap(), syrp_geom::Rect::new(0.0, -1.0, 9.0, 2.0));
    /// ```
    #[doc(alias = "addLineSegment")]
    fn add_line_segment(&mut self, line: Line<f32>, thickness: f32);

    /// Adds every subpath of `other`, moved by `transform`. This path keeps its own fill rule.
    /// ```
    /// use syrp_geom::{AffineTransform, Point, Rect};
    /// use syrp_gfx::PathExt;
    /// let mut a = syrp_gfx_api::Path::new();
    /// a.add_rectangle(Rect::new(0.0, 0.0, 1.0, 1.0));
    /// let mut b = syrp_gfx_api::Path::new();
    /// b.add_path(&a, &AffineTransform::translation(5.0, 0.0));
    /// assert_eq!(b.as_view().points()[0], Point::new(5.0, 0.0));
    /// ```
    #[doc(alias = "addPath")]
    fn add_path<'p>(&mut self, other: impl Into<PathView<'p>>, transform: &AffineTransform);

    /// Moves every point by `transform`.
    /// ```
    /// use syrp_geom::{AffineTransform, Point};
    /// use syrp_gfx::PathExt;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.line_to(1.0, 1.0);
    /// p.apply_transform(&AffineTransform::translation(2.0, 0.0));
    /// assert_eq!(p.as_view().points(), &[Point::new(2.0, 0.0), Point::new(3.0, 1.0)]);
    /// ```
    #[doc(alias = "applyTransform")]
    fn apply_transform(&mut self, transform: &AffineTransform);

    /// Scales and moves the path to fit `area`, centred if `preserve_proportions` leaves room.
    /// See [`PathQuery::transform_to_scale_to_fit`].
    /// ```
    /// use syrp_geom::Rect;
    /// use syrp_gfx::PathExt;
    /// let mut p = syrp_gfx_api::Path::new();
    /// p.add_rectangle(Rect::new(5.0, 5.0, 1.0, 1.0));
    /// p.scale_to_fit(Rect::new(0.0, 0.0, 30.0, 20.0), false);
    /// assert_eq!(p.bounds(), Some(Rect::new(0.0, 0.0, 30.0, 20.0)));
    /// ```
    #[doc(alias = "scaleToFit")]
    fn scale_to_fit(&mut self, area: Rect<f32>, preserve_proportions: bool);
}

impl PathExt for Path {
    fn add_rectangle<T: Coord>(&mut self, rect: Rect<T>) {
        shapes::rounded_rect(self, rect.cast(), 0.0, 0.0, RectCorners::NONE);
    }

    fn add_rounded_rectangle_corners<T: Coord>(
        &mut self,
        rect: Rect<T>,
        corner_width: f32,
        corner_height: f32,
        corners: RectCorners,
    ) {
        shapes::rounded_rect(self, rect.cast(), corner_width, corner_height, corners);
    }

    fn add_ellipse<T: Coord>(&mut self, area: Rect<T>) {
        shapes::EllipseFrame::fitting(area.cast()).add_whole(self, false);
    }

    fn add_centred_arc(
        &mut self,
        centre: Point<f32>,
        radius_x: f32,
        radius_y: f32,
        rotation: f32,
        from: f32,
        to: f32,
        start_new_sub_path: bool,
    ) {
        let frame = shapes::EllipseFrame::new(centre.cast(), radius_x, radius_y, rotation);
        frame.add_arc(self, from.into(), to.into(), start_new_sub_path);
    }

    fn add_arc<T: Coord>(&mut self, area: Rect<T>, from: f32, to: f32, start_new_sub_path: bool) {
        let frame = shapes::EllipseFrame::fitting(area.cast());
        frame.add_arc(self, from.into(), to.into(), start_new_sub_path);
    }

    fn add_pie_segment<T: Coord>(
        &mut self,
        area: Rect<T>,
        from: f32,
        to: f32,
        inner_proportion: f32,
    ) {
        shapes::pie_segment(self, area.cast(), from.into(), to.into(), inner_proportion);
    }

    fn add_triangle(&mut self, p1: Point<f32>, p2: Point<f32>, p3: Point<f32>) {
        shapes::closed_polyline(self, [p1, p2, p3]);
    }

    fn add_quadrilateral(
        &mut self,
        p1: Point<f32>,
        p2: Point<f32>,
        p3: Point<f32>,
        p4: Point<f32>,
    ) {
        shapes::closed_polyline(self, [p1, p2, p3, p4]);
    }

    fn add_polygon(&mut self, centre: Point<f32>, sides: usize, radius: f32, start_angle: f32) {
        shapes::spokes(self, centre, sides, &[radius], start_angle);
    }

    fn add_star(
        &mut self,
        centre: Point<f32>,
        points: usize,
        inner_radius: f32,
        outer_radius: f32,
        start_angle: f32,
    ) {
        let radii = [outer_radius, inner_radius];
        shapes::spokes(self, centre, points, &radii, start_angle);
    }

    fn add_arrow(&mut self, line: Line<f32>, thickness: f32, head_width: f32, head_length: f32) {
        shapes::arrow(self, line, thickness, head_width, head_length);
    }

    fn add_line_segment(&mut self, line: Line<f32>, thickness: f32) {
        shapes::line_segment(self, line, thickness);
    }

    fn add_path<'p>(&mut self, other: impl Into<PathView<'p>>, transform: &AffineTransform) {
        shapes::append(self, other.into(), transform);
    }

    fn apply_transform(&mut self, transform: &AffineTransform) {
        *self = self.transformed(transform);
    }

    fn scale_to_fit(&mut self, area: Rect<f32>, preserve_proportions: bool) {
        let t = self.transform_to_scale_to_fit(area, preserve_proportions, Justification::CENTRED);
        self.apply_transform(&t);
    }
}
