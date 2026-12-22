// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The geometry behind the shape builders. Everything is worked out in `f64` and rounded to
//! `f32` once, when a point is recorded.

use core::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};

use syrp_geom::{AffineTransform, Line, Point, Rect};
use syrp_gfx_api::{Path, PathEl, PathView};

use super::RectCorners;
use super::segments::Segment;

/// The most of an arc that one cubic covers. The error of the usual tangent-length construction
/// grows with the sixth power of the angle; at 45 degrees it is about 4 parts in a million.
const MAX_CUBIC_SWEEP: f64 = FRAC_PI_4;

/// An ellipse as a map from the unit circle: centre plus the images of the two unit axes.
pub(crate) struct EllipseFrame {
    centre: Point<f64>,
    x_axis: Point<f64>,
    y_axis: Point<f64>,
}

impl EllipseFrame {
    pub(super) fn new(centre: Point<f64>, rx: f32, ry: f32, rotation: f32) -> Self {
        let (rx, ry) = (f64::from(rx), f64::from(ry));
        let (s, c) = f64::from(rotation).sin_cos();
        EllipseFrame {
            centre,
            x_axis: Point::new(rx * c, rx * s),
            y_axis: Point::new(-ry * s, ry * c),
        }
    }

    pub(super) fn fitting(area: Rect<f64>) -> Self {
        EllipseFrame {
            centre: area.centre(),
            x_axis: Point::new(area.width() * 0.5, 0.0),
            y_axis: Point::new(0.0, area.height() * 0.5),
        }
    }

    pub(crate) fn circle(centre: Point<f64>, radius: f64) -> Self {
        EllipseFrame {
            centre,
            x_axis: Point::new(radius, 0.0),
            y_axis: Point::new(0.0, radius),
        }
    }

    fn scaled(&self, k: f64) -> Self {
        EllipseFrame {
            centre: self.centre,
            x_axis: self.x_axis * k,
            y_axis: self.y_axis * k,
        }
    }

    fn at(&self, unit: Point<f64>) -> Point<f64> {
        self.centre + self.x_axis * unit.x + self.y_axis * unit.y
    }

    /// The point at `angle`, clockwise from 12 o'clock.
    fn point(&self, angle: f64) -> Point<f32> {
        self.at(on_unit(angle)).cast()
    }

    /// Appends cubics from `from` to `to`; the path must already be at `point(from)`.
    pub(super) fn curve_to(&self, path: &mut Path, from: f64, to: f64) {
        self.cubics(from, to, |a, b, end| Segment::Cubic(a, b, end).record(path));
    }

    /// Hands out the cubics from `from` to `to`, each as two controls and an end.
    pub(crate) fn cubics(
        &self,
        from: f64,
        to: f64,
        mut push: impl FnMut(Point<f64>, Point<f64>, Point<f64>),
    ) {
        let sweep = to - from;
        let count = (sweep.abs() / MAX_CUBIC_SWEEP - 1e-6).ceil().max(1.0);
        let step = sweep / count;
        let handle = 4.0 / 3.0 * (step / 4.0).tan();
        for i in 0..count as usize {
            let (a, b) = (from + step * i as f64, from + step * (i + 1) as f64);
            let (pa, pb) = (on_unit(a), on_unit(b));
            // The clockwise tangent of a unit-circle point (x, y) is (-y, x) with y downwards.
            let c1 = self.at(pa + Point::new(-pa.y, pa.x) * handle);
            let c2 = self.at(pb - Point::new(-pb.y, pb.x) * handle);
            push(c1, c2, self.at(pb));
        }
    }

    pub(super) fn add_arc(&self, path: &mut Path, from: f64, to: f64, start_new: bool) {
        let Some(sweep) = bounded_sweep(from, to) else {
            return;
        };
        let start = self.point(from);
        if start_new || path.is_empty() {
            path.move_to(start.x, start.y);
        } else {
            path.line_to(start.x, start.y);
        }
        self.curve_to(path, from, from + sweep);
    }

    /// Adds the closed ellipse from 12 o'clock, clockwise unless `reverse`.
    pub(super) fn add_whole(&self, path: &mut Path, reverse: bool) {
        let start = self.point(0.0);
        path.move_to(start.x, start.y);
        self.curve_to(path, 0.0, if reverse { -TAU } else { TAU });
        path.close();
    }
}

fn on_unit(angle: f64) -> Point<f64> {
    let (s, c) = angle.sin_cos();
    Point::new(s, -c)
}

/// `to - from`, with whole extra turns beyond the second removed so that the number of cubics is
/// bounded. `None` if either angle is not finite.
fn bounded_sweep(from: f64, to: f64) -> Option<f64> {
    let sweep = to - from;
    if !sweep.is_finite() {
        None
    } else if sweep.abs() > TAU {
        Some((sweep.abs() % TAU + TAU).copysign(sweep))
    } else {
        Some(sweep)
    }
}

pub(super) fn closed_polyline(path: &mut Path, points: impl IntoIterator<Item = Point<f32>>) {
    let mut points = points.into_iter();
    let Some(first) = points.next() else { return };
    path.move_to(first.x, first.y);
    for p in points {
        path.line_to(p.x, p.y);
    }
    path.close();
}

pub(super) fn rounded_rect(
    path: &mut Path,
    r: Rect<f64>,
    corner_w: f32,
    corner_h: f32,
    corners: RectCorners,
) {
    // `max` before `min` turns NaN into 0.
    let cw = f64::from(corner_w).max(0.0).min(r.width() * 0.5);
    let ch = f64::from(corner_h).max(0.0).min(r.height() * 0.5);
    let corners = if cw > 0.0 && ch > 0.0 {
        corners
    } else {
        RectCorners::NONE
    };
    let (left, top, right, bottom) = (r.x(), r.y(), r.right(), r.bottom());
    // Clockwise from the top left: the corner, the inward direction, and where its arc starts.
    let table = [
        (RectCorners::TOP_LEFT, left, top, 1.0, 1.0, -FRAC_PI_2),
        (RectCorners::TOP_RIGHT, right, top, -1.0, 1.0, 0.0),
        (
            RectCorners::BOTTOM_RIGHT,
            right,
            bottom,
            -1.0,
            -1.0,
            FRAC_PI_2,
        ),
        (RectCorners::BOTTOM_LEFT, left, bottom, 1.0, -1.0, PI),
    ];
    for (i, (corner, x, y, dx, dy, from)) in table.into_iter().enumerate() {
        let round = corners.contains(corner);
        let frame = EllipseFrame {
            centre: Point::new(x + dx * cw, y + dy * ch),
            x_axis: Point::new(cw, 0.0),
            y_axis: Point::new(0.0, ch),
        };
        let start = if round {
            frame.point(from)
        } else {
            Point::new(x, y).cast()
        };
        if i == 0 {
            path.move_to(start.x, start.y);
        } else {
            path.line_to(start.x, start.y);
        }
        if round {
            frame.curve_to(path, from, from + FRAC_PI_2);
        }
    }
    path.close();
}

pub(super) fn pie_segment(path: &mut Path, area: Rect<f64>, from: f64, to: f64, inner: f32) {
    let sweep = to - from;
    if !sweep.is_finite() {
        return;
    }
    let outer = EllipseFrame::fitting(area);
    let hollow = (inner > 0.0).then(|| outer.scaled(inner.into()));
    // Angles arrive as `f32`, whose 2 pi can fall just short of the real one.
    if sweep.abs() >= TAU - 1e-6 {
        outer.add_whole(path, sweep < 0.0);
        if let Some(hollow) = hollow {
            hollow.add_whole(path, sweep > 0.0);
        }
        return;
    }
    outer.add_arc(path, from, to, true);
    match hollow {
        Some(hollow) => hollow.add_arc(path, to, from, false),
        None => {
            let c: Point<f32> = outer.centre.cast();
            path.line_to(c.x, c.y);
        }
    }
    path.close();
}

/// A closed shape with `count * radii.len()` corners at equal angles, cycling through `radii`.
pub(super) fn spokes(path: &mut Path, centre: Point<f32>, count: usize, radii: &[f32], start: f32) {
    if count < 2 || !start.is_finite() {
        return;
    }
    let step = TAU / (count as f64 * radii.len() as f64);
    let centre: Point<f64> = centre.cast();
    let rings = (0..count).flat_map(|i| radii.iter().enumerate().map(move |(j, r)| (i, j, *r)));
    closed_polyline(
        path,
        rings.map(|(i, j, r)| {
            let k = i as f64 * radii.len() as f64 + j as f64;
            (centre + on_unit(f64::from(start) + step * k) * f64::from(r)).cast()
        }),
    );
}

/// Points placed along a line and across it: `(distance from the start, offset to the right)`.
fn along_line(line: Line<f32>) -> Option<(f64, impl Fn(f64, f64) -> Point<f32>)> {
    let (a, b): (Point<f64>, Point<f64>) = (line.start.cast(), line.end.cast());
    let len = a.distance_from(b);
    if len <= 0.0 || !len.is_finite() {
        return None;
    }
    let dir = (b - a) * (1.0 / len);
    let right = Point::new(-dir.y, dir.x);
    Some((len, move |along, across| {
        (a + dir * along + right * across).cast()
    }))
}

pub(super) fn line_segment(path: &mut Path, line: Line<f32>, thickness: f32) {
    let Some((len, at)) = along_line(line) else {
        return;
    };
    let h = f64::from(thickness) * 0.5;
    closed_polyline(path, [at(0.0, -h), at(len, -h), at(len, h), at(0.0, h)]);
}

pub(super) fn arrow(path: &mut Path, line: Line<f32>, thickness: f32, head_w: f32, head_len: f32) {
    let Some((len, at)) = along_line(line) else {
        return;
    };
    let (h, w) = (f64::from(thickness) * 0.5, f64::from(head_w) * 0.5);
    let neck = len - f64::from(head_len).max(0.0).min(len);
    closed_polyline(
        path,
        [
            at(0.0, -h),
            at(neck, -h),
            at(neck, -w),
            at(len, 0.0),
            at(neck, w),
            at(neck, h),
            at(0.0, h),
        ],
    );
}

pub(super) fn append(path: &mut Path, other: PathView<'_>, transform: &AffineTransform) {
    let t = |p: Point<f32>| transform.transform_point(p);
    for el in other.elements() {
        match el {
            PathEl::MoveTo(p) => {
                let p = t(p);
                path.move_to(p.x, p.y);
            }
            PathEl::LineTo(p) => {
                let p = t(p);
                path.line_to(p.x, p.y);
            }
            PathEl::QuadTo(c, p) => {
                let (c, p) = (t(c), t(p));
                path.quad_to(c.x, c.y, p.x, p.y);
            }
            PathEl::CubicTo(c1, c2, p) => {
                let (c1, c2, p) = (t(c1), t(c2), t(p));
                path.cubic_to(c1.x, c1.y, c2.x, c2.y, p.x, p.y);
            }
            PathEl::Close => path.close(),
        }
    }
}
