// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The stroker: a subpath becomes a chain of straight edges, and each edge a quad as wide as the
//! stroke.
//!
//! Why filling the outline is safe: a quad per edge and an outer wedge per join, all wound the
//! same way, cover exactly the stroke, and every winding number is the count of pieces covering a
//! point. Drawing both sides of the chain, with the inner side of a join going through the
//! corner itself, is the boundary of that sum, so a point in the stroke never cancels to 0.
//! Where the two inner edges meet well within both edges, their meeting point replaces the
//! detour; that only removes a piece the two quads cover twice.

use syrp_geom::{AffineTransform, Point};
use syrp_gfx_api::{Cap, Join, Path, PathView, StrokeRef};

use crate::path::segments::{Segment, SubPath, subpaths, unit};
use crate::path::shapes::EllipseFrame;
use crate::path::{PathFlattener, PathQuery, TOLERANCE_FOR_MEASUREMENT};

type P = Point<f64>;

/// Tangents closer than this, in radians, continue smoothly from one segment to the next.
const SMOOTH_TURN: f64 = 0.01;

fn dot(a: P, b: P) -> f64 {
    a.x * b.x + a.y * b.y
}

fn cross(a: P, b: P) -> f64 {
    a.x * b.y - a.y * b.x
}

/// How far to turn from `a` to `b`: positive is clockwise on screen, half a turn is positive.
fn turn(a: P, b: P) -> f64 {
    let angle = cross(a, b).atan2(dot(a, b));
    if angle <= -core::f64::consts::PI {
        core::f64::consts::PI
    } else {
        angle
    }
}

/// One straight piece of the flattened subpath. The directions at its ends are the piece's own,
/// except where a curve really ends: there they are the curve's tangents, so that caps and
/// corners sit at the true angle.
#[derive(Clone, Copy, Debug)]
struct Edge {
    from: P,
    to: P,
    dir_from: P,
    dir_to: P,
    /// Whether the join after this edge is part of a smooth curve.
    smooth_after: bool,
}

impl Edge {
    fn length(&self) -> f64 {
        self.from.distance_from(self.to)
    }
}

/// One side of the outline, in the direction of the path.
#[derive(Default)]
struct Side {
    start: Option<P>,
    segments: Vec<Segment>,
}

impl Side {
    fn line_to(&mut self, p: P) {
        let at = self.segments.last().map(|s| s.end()).or(self.start);
        if self.start.is_none() {
            self.start = Some(p);
        } else if at != Some(p) {
            self.segments.push(Segment::Line(p));
        }
    }

    /// An arc around `centre` from offset `from`, turning by `angle`.
    fn arc(&mut self, centre: P, from: P, angle: f64) {
        self.line_to(centre + from);
        let begin = from.x.atan2(-from.y); // from 12 o'clock
        let frame = EllipseFrame::circle(centre, from.x.hypot(from.y));
        let segments = &mut self.segments;
        frame.cubics(begin, begin + angle, |a, b, end| {
            segments.push(Segment::Cubic(a, b, end));
        });
    }

    fn into_subpath(self, closed: bool) -> Option<SubPath> {
        Some(SubPath {
            start: self.start?,
            segments: self.segments,
            closed,
        })
    }
}

/// The stroke's shape without its dashes.
#[derive(Clone, Copy, Debug)]
pub(super) struct Pen {
    half: f64,
    join: Join,
    cap: Cap,
    /// The caps of open subpaths; an arrowhead replaces one with a flat end.
    pub(super) start_cap: Cap,
    pub(super) end_cap: Cap,
    miter_limit: f64,
    tolerance: f64,
}

impl Pen {
    pub(super) fn new(stroke: StrokeRef<'_>, tolerance: f32) -> Self {
        let tolerance = if tolerance > 0.0 {
            tolerance
        } else {
            TOLERANCE_FOR_MEASUREMENT
        };
        Pen {
            half: f64::from(stroke.width()) * 0.5,
            join: stroke.join(),
            cap: stroke.cap(),
            start_cap: stroke.cap(),
            end_cap: stroke.cap(),
            miter_limit: f64::from(stroke.miter_limit()),
            // One half for flattening curves, the other for simplifying their joins.
            tolerance: f64::from(tolerance) * 0.5,
        }
    }

    /// Appends the outline of every subpath of `path` to `out`.
    pub(super) fn stroke(&self, path: PathView<'_>, transform: &AffineTransform, out: &mut Path) {
        if self.half <= 0.0 || !self.half.is_finite() {
            return;
        }
        let moved = path.transformed(transform);
        let mut lines = PathFlattener::new(
            moved.as_view(),
            &AffineTransform::IDENTITY,
            self.tolerance as f32,
        );
        for sub in subpaths(moved.as_view()) {
            let drawn = sub.closed || !sub.segments.is_empty();
            let edges = self.edges(&sub, &mut lines);
            if !edges.is_empty() {
                self.outline(&edges, sub.closed, out);
            } else if drawn {
                self.dot(sub.start, out);
            }
        }
    }

    /// The subpath as edges that all have a direction. Takes this subpath's lines from `lines`.
    fn edges(&self, sub: &SubPath, lines: &mut PathFlattener<'_>) -> Vec<Edge> {
        let mut edges: Vec<Edge> = Vec::new();
        // The true directions where the previous drawn segment ended and the first one started.
        let mut previous: Option<P> = None;
        let mut first: Option<P> = None;
        let mut from = sub.start;
        let close = sub.closed.then_some(Segment::Line(sub.start));
        for segment in sub.segments.iter().copied().chain(close) {
            let tangents = segment.tangents(from);
            from = segment.end();
            if let (Some((start, _)), Some(end)) = (tangents, previous) {
                corner(&mut edges, end, start, self.half);
            }
            let begin = edges.len();
            for line in lines.by_ref() {
                let (a, b): (P, P) = (line.start().cast(), line.end().cast());
                if let Some((dir, _)) = unit(b - a) {
                    edges.push(Edge {
                        from: a,
                        to: b,
                        dir_from: dir,
                        dir_to: dir,
                        smooth_after: true,
                    });
                }
                if !line.ends_inside_curve() {
                    break;
                }
            }
            if let (Some((start, end)), true) = (tangents, edges.len() > begin) {
                // Until the next segment shows that it continues smoothly, this end is a corner.
                let smooth_start = previous.is_some_and(|p| turn(p, start).abs() < SMOOTH_TURN);
                if !smooth_start && first.is_some() {
                    aim_start(&mut edges, begin, start, self.half);
                }
                first = first.or(Some(start));
                previous = Some(end);
            }
        }
        if let (Some(start), Some(end)) = (first, previous)
            && !(sub.closed && turn(end, start).abs() < SMOOTH_TURN)
        {
            aim_start(&mut edges, 0, start, self.half);
            aim_end(&mut edges, end, self.half);
        }
        edges
    }

    fn outline(&self, edges: &[Edge], closed: bool, out: &mut Path) {
        let (mut left, mut right) = (Side::default(), Side::default());
        let (first, last) = (&edges[0], &edges[edges.len() - 1]);
        let offset = |dir: P| Point::new(dir.y, -dir.x) * self.half;
        if !closed {
            left.line_to(first.from + offset(first.dir_from));
            right.line_to(first.from - offset(first.dir_from));
        }
        for pair in edges.windows(2) {
            self.join(&pair[0], &pair[1], &mut left, &mut right);
        }
        if closed {
            self.join(last, first, &mut left, &mut right);
            for side in [
                left.into_subpath(true),
                right.into_subpath(true).map(SubPath::reversed),
            ] {
                side.inspect(|s| s.record(out));
            }
            return;
        }
        left.line_to(last.to + offset(last.dir_to));
        right.line_to(last.to - offset(last.dir_to));
        self.end(self.end_cap, &mut left, last.to, last.dir_to);
        if let Some(back) = right.into_subpath(false).map(SubPath::reversed) {
            left.line_to(back.start);
            left.segments.extend(back.segments);
        }
        self.end(self.start_cap, &mut left, first.from, -first.dir_from);
        left.into_subpath(true).inspect(|s| s.record(out));
    }

    /// Goes round the end of the stroke at `at`, facing `dir`, from its left to its right.
    fn end(&self, cap: Cap, side: &mut Side, at: P, dir: P) {
        let left = Point::new(dir.y, -dir.x) * self.half;
        match cap {
            Cap::Butt => {}
            Cap::Square => {
                let on = dir * self.half;
                side.line_to(at + left + on);
                side.line_to(at - left + on);
            }
            Cap::Round => side.arc(at, left, core::f64::consts::PI),
        }
    }

    fn dot(&self, at: P, out: &mut Path) {
        let mut side = Side::default();
        match self.cap {
            Cap::Butt => return,
            Cap::Round => side.arc(at, Point::new(0.0, -self.half), core::f64::consts::TAU),
            Cap::Square => {
                for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                    side.line_to(at + Point::new(x, y) * self.half);
                }
            }
        }
        side.into_subpath(true).inspect(|s| s.record(out));
    }

    /// Adds the join between two edges to both sides, from the end of `a` to the start of `b`.
    fn join(&self, a: &Edge, b: &Edge, left: &mut Side, right: &mut Side) {
        let at = a.to;
        let angle = turn(a.dir_to, b.dir_from);
        // The outer side is the left one when turning clockwise.
        let (outer, inner, sign) = if angle >= 0.0 {
            (left, right, 1.0)
        } else {
            (right, left, -1.0)
        };
        let offset = |dir: P| Point::new(dir.y, -dir.x) * (self.half * sign);
        let (out_a, out_b) = (offset(a.dir_to), offset(b.dir_from));

        // How far the mitre point is from the corner, relative to half the width, minus 1.
        let reach = 1.0 / (angle * 0.5).cos();
        let point = at + (out_a + out_b) * (0.5 * reach * reach);
        let style = if !a.smooth_after {
            self.join
        } else if self.half * (reach - 1.0) <= self.tolerance {
            Join::Miter
        } else {
            Join::Round
        };
        match style {
            Join::Miter if a.smooth_after || reach <= self.miter_limit => outer.line_to(point),
            Join::Round => outer.arc(at, out_a, angle),
            Join::Miter | Join::Bevel => {
                outer.line_to(at + out_a);
                outer.line_to(at + out_b);
            }
        }

        match self.inner_meeting(a, b, angle, sign) {
            Some(meeting) => inner.line_to(meeting),
            None => {
                inner.line_to(at - out_a);
                inner.line_to(at);
                inner.line_to(at - out_b);
            }
        }
    }

    /// Where the inner edges of two quads cross, if that is in the nearer half of both and the
    /// quads overlap everything that using it would cut off.
    fn inner_meeting(&self, a: &Edge, b: &Edge, angle: f64, sign: f64) -> Option<P> {
        let offset = |dir: P| Point::new(dir.y, -dir.x) * (-self.half * sign);
        let (a0, a1) = (a.from + offset(a.dir_from), a.to + offset(a.dir_to));
        let (b0, b1) = (b.from + offset(b.dir_from), b.to + offset(b.dir_to));
        if a1.distance_from(b0) <= self.half * 1e-6 {
            return Some(b0);
        }
        if self.half * angle.sin().abs() > a.length().min(b.length()) || angle.abs() > 3.0 {
            return None;
        }
        let (da, db) = (a1 - a0, b1 - b0);
        let denominator = cross(da, db);
        let t = cross(b0 - a0, db) / denominator;
        let u = cross(b0 - a0, da) / denominator;
        ((0.5..=1.0).contains(&t) && (0.0..=0.5).contains(&u)).then(|| a0 + da * t)
    }
}

/// Marks the end of the last edge as a corner between the directions `end` and `start`, unless
/// they are the same.
fn corner(edges: &mut Vec<Edge>, end: P, start: P, half: f64) {
    if turn(end, start).abs() >= SMOOTH_TURN {
        aim_end(edges, end, half);
    }
}

/// Gives the last edge the direction `dir` at its end and makes what follows a corner.
fn aim_end(edges: &mut Vec<Edge>, dir: P, half: f64) {
    let Some(edge) = edges.last_mut() else { return };
    if can_aim(edge, dir, half) {
        edge.dir_to = dir;
        edge.smooth_after = false;
    } else {
        let at = edge.to;
        edges.push(Edge {
            from: at,
            to: at,
            dir_from: dir,
            dir_to: dir,
            smooth_after: false,
        });
    }
}

/// Gives the edge at `index` the direction `dir` at its start.
fn aim_start(edges: &mut Vec<Edge>, index: usize, dir: P, half: f64) {
    if can_aim(&edges[index], dir, half) {
        edges[index].dir_from = dir;
    } else {
        let at = edges[index].from;
        edges.insert(
            index,
            Edge {
                from: at,
                to: at,
                dir_from: dir,
                dir_to: dir,
                smooth_after: true,
            },
        );
    }
}

/// Whether turning one end of the edge's quad to `dir` leaves it a proper quad. If not, a
/// separate edge without length has to carry the direction.
fn can_aim(edge: &Edge, dir: P, half: f64) -> bool {
    turn(edge.dir_from, dir)
        .abs()
        .max(turn(edge.dir_to, dir).abs())
        * half
        <= edge.length() * 0.25
}
