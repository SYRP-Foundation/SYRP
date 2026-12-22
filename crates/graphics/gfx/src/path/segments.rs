// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! A path split into subpaths of `f64` segments, for the operations that edit whole subpaths.

use syrp_geom::Point;
use syrp_gfx_api::{Path, PathEl, PathView};

use super::shapes::EllipseFrame;

type P = Point<f64>;

/// One drawn segment; its start is the end of the one before.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Segment {
    Line(P),
    Quad(P, P),
    Cubic(P, P, P),
}

impl Segment {
    pub(crate) fn end(self) -> P {
        match self {
            Segment::Line(p) | Segment::Quad(_, p) | Segment::Cubic(_, _, p) => p,
        }
    }

    pub(crate) fn point_at(self, from: P, t: f64) -> P {
        let u = 1.0 - t;
        match self {
            Segment::Line(p) => from * u + p * t,
            Segment::Quad(c, p) => from * (u * u) + c * (2.0 * u * t) + p * (t * t),
            Segment::Cubic(a, b, p) => {
                from * (u * u * u) + a * (3.0 * u * u * t) + b * (3.0 * u * t * t) + p * (t * t * t)
            }
        }
    }

    /// The part between `a` and `b` of a segment that starts at `from`: its start, and the rest.
    pub(crate) fn part(self, from: P, a: f64, b: f64) -> (P, Segment) {
        if a <= 0.0 && b >= 1.0 {
            return (from, self);
        }
        let mix = |p: P, q: P, t: f64| p * (1.0 - t) + q * t;
        // The polar form of a quadratic: the same parameter twice gives the curve's point, two
        // different ones give the control point between them.
        let quad = |p: [P; 3], s: f64, t: f64| mix(mix(p[0], p[1], s), mix(p[1], p[2], s), t);
        let start = self.point_at(from, a);
        let end = if b >= 1.0 {
            self.end()
        } else {
            self.point_at(from, b)
        };
        let rest = match self {
            Segment::Line(_) => Segment::Line(end),
            Segment::Quad(c, p) => Segment::Quad(quad([from, c, p], a, b), end),
            Segment::Cubic(c, d, p) => {
                let polar = |s, t, u| mix(quad([from, c, d], s, t), quad([c, d, p], s, t), u);
                Segment::Cubic(polar(a, a, b), polar(a, b, b), end)
            }
        };
        (start, rest)
    }

    /// The directions at both ends, for a segment that starts at `from`: towards the first and
    /// from the last control point that is somewhere else. `None` if the segment is a point.
    pub(crate) fn tangents(self, from: P) -> Option<(P, P)> {
        let points = match self {
            Segment::Line(p) => [from, from, p, p],
            Segment::Quad(c, p) => [from, c, c, p],
            Segment::Cubic(a, b, p) => [from, a, b, p],
        };
        let end = points[3];
        let first = points.iter().find_map(|q| unit(*q - from))?;
        let last = points.iter().rev().find_map(|q| unit(end - *q))?;
        Some((first.0, last.0))
    }

    /// The same curve run backwards, for a segment that started at `start`.
    fn reversed(self, start: P) -> Segment {
        match self {
            Segment::Line(_) => Segment::Line(start),
            Segment::Quad(c, _) => Segment::Quad(c, start),
            Segment::Cubic(a, b, _) => Segment::Cubic(b, a, start),
        }
    }

    pub(super) fn record(self, path: &mut Path) {
        match self {
            Segment::Line(p) => {
                let p: Point<f32> = p.cast();
                path.line_to(p.x, p.y);
            }
            Segment::Quad(c, p) => {
                let (c, p): (Point<f32>, Point<f32>) = (c.cast(), p.cast());
                path.quad_to(c.x, c.y, p.x, p.y);
            }
            Segment::Cubic(a, b, p) => {
                let (a, b): (Point<f32>, Point<f32>) = (a.cast(), b.cast());
                let p: Point<f32> = p.cast();
                path.cubic_to(a.x, a.y, b.x, b.y, p.x, p.y);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SubPath {
    pub(crate) start: P,
    pub(crate) segments: Vec<Segment>,
    pub(crate) closed: bool,
}

impl SubPath {
    pub(crate) fn end(&self) -> P {
        self.segments.last().map_or(self.start, |s| s.end())
    }

    pub(crate) fn record(&self, path: &mut Path) {
        let start: Point<f32> = self.start.cast();
        path.move_to(start.x, start.y);
        for s in &self.segments {
            s.record(path);
        }
        if self.closed {
            path.close();
        }
    }

    pub(crate) fn reversed(mut self) -> SubPath {
        let end = self.end();
        let from = if self.closed { self.start } else { end };
        let mut out = Vec::with_capacity(self.segments.len() + 1);
        if self.closed && end != self.start {
            // The line that `close` implied now comes first.
            out.push(Segment::Line(end));
        }
        while let Some(s) = self.segments.pop() {
            out.push(s.reversed(self.end()));
        }
        if self.closed && matches!(out.last(), Some(Segment::Line(_))) {
            out.pop(); // `close` draws it.
        }
        SubPath {
            start: from,
            segments: out,
            closed: self.closed,
        }
    }
}

pub(crate) fn subpaths(path: PathView<'_>) -> Vec<SubPath> {
    let mut out: Vec<SubPath> = Vec::new();
    for el in path.elements() {
        let segment = match el {
            PathEl::MoveTo(p) => {
                out.push(SubPath {
                    start: p.cast(),
                    segments: Vec::new(),
                    closed: false,
                });
                continue;
            }
            PathEl::Close => {
                if let Some(s) = out.last_mut() {
                    s.closed = true;
                }
                continue;
            }
            PathEl::LineTo(p) => Segment::Line(p.cast()),
            PathEl::QuadTo(c, p) => Segment::Quad(c.cast(), p.cast()),
            PathEl::CubicTo(a, b, p) => Segment::Cubic(a.cast(), b.cast(), p.cast()),
        };
        if let Some(s) = out.last_mut() {
            s.segments.push(segment);
        }
    }
    out
}

fn with_rule_of(path: PathView<'_>) -> Path {
    let mut out = Path::new();
    out.set_fill_rule(path.fill_rule());
    out
}

pub(super) fn reversed(path: PathView<'_>) -> Path {
    let mut out = with_rule_of(path);
    for s in subpaths(path).into_iter().rev() {
        s.reversed().record(&mut out);
    }
    out
}

/// An arc that replaces the corner `at` between lines from `a` and to `b`: where it starts, its
/// centre and radius, and the angles it covers. `None` where the lines do not turn.
struct Fillet {
    enter: P,
    centre: P,
    radius: f64,
    from: f64,
    sweep: f64,
}

/// The direction and length of `v`, or `None` if it has no usable direction.
pub(crate) fn unit(v: P) -> Option<(P, f64)> {
    let len = v.x.hypot(v.y);
    (len > 0.0 && len.is_finite()).then(|| (v * (1.0 / len), len))
}

fn fillet(a: P, at: P, b: P, radius: f64) -> Option<Fillet> {
    let ((d1, len1), (d2, len2)) = (unit(at - a)?, unit(b - at)?);
    let (cross, dot) = (d1.x * d2.y - d1.y * d2.x, d1.x * d2.x + d1.y * d2.y);
    let turn = cross.atan2(dot);
    // Straight on, or straight back on itself: there is no arc tangent to both lines.
    if turn.abs() < 1e-6 || core::f64::consts::PI - turn.abs() < 1e-6 {
        return None;
    }
    let half = (turn.abs() * 0.5).tan();
    // Each line may lend at most half of itself to each of its two corners.
    let reach = (radius * half).min(len1.min(len2) * 0.5);
    let radius = reach / half;
    let enter = at - d1 * reach;
    let inward = Point::new(-d1.y, d1.x) * turn.signum();
    let centre = enter + inward * radius;
    Some(Fillet {
        enter,
        centre,
        radius,
        // From the centre, the arc starts opposite to `inward`; angles are from 12 o'clock.
        from: (-inward.x).atan2(inward.y),
        sweep: turn,
    })
}

impl Fillet {
    fn record(&self, path: &mut Path, first: bool) {
        let frame = EllipseFrame::circle(self.centre, self.radius);
        let enter: Point<f32> = self.enter.cast();
        if first {
            path.move_to(enter.x, enter.y);
        } else {
            path.line_to(enter.x, enter.y);
        }
        frame.curve_to(path, self.from, self.from + self.sweep);
    }
}

pub(super) fn with_rounded_corners(path: PathView<'_>, radius: f32) -> Path {
    let mut out = with_rule_of(path);
    // NaN fails the comparison too.
    let radius = if radius > 0.0 { f64::from(radius) } else { 0.0 };
    for mut sub in subpaths(path) {
        if sub.closed && sub.end() != sub.start {
            // Make the closing line explicit so that its two corners are ordinary ones.
            sub.segments.push(Segment::Line(sub.start));
        }
        let n = sub.segments.len();
        let start_of = |i: usize| {
            if i == 0 {
                sub.start
            } else {
                sub.segments[i - 1].end()
            }
        };
        // The fillet at the start of segment `i`, which joins the previous one there.
        let corner = |i: usize| {
            let prev = match i {
                0 if sub.closed && n > 0 => n - 1,
                0 => return None,
                _ => i - 1,
            };
            match (radius > 0.0, sub.segments.get(prev), sub.segments.get(i)) {
                (true, Some(Segment::Line(at)), Some(Segment::Line(b))) => {
                    fillet(start_of(prev), *at, *b, radius)
                }
                _ => None,
            }
        };
        let first = corner(0);
        match &first {
            Some(f) => f.record(&mut out, true),
            None => {
                let start: Point<f32> = sub.start.cast();
                out.move_to(start.x, start.y);
            }
        }
        for (i, segment) in sub.segments.iter().enumerate() {
            let last = i + 1 == n;
            match corner(i + 1) {
                Some(f) => f.record(&mut out, false),
                // `close` draws a final straight line back to the start.
                None if last && sub.closed && matches!(segment, Segment::Line(_)) => {}
                None => segment.record(&mut out),
            }
        }
        if sub.closed {
            out.close();
        }
    }
    out
}
