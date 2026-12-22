// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! A path split into subpaths of `f64` segments, for the operations that need whole segments.

use syrp_geom::Point;
use syrp_gfx_api::{PathEl, PathView};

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
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SubPath {
    pub(crate) start: P,
    pub(crate) segments: Vec<Segment>,
}

pub(crate) fn subpaths(path: PathView<'_>) -> Vec<SubPath> {
    let mut out: Vec<SubPath> = Vec::new();
    for el in path.elements() {
        let segment = match el {
            PathEl::MoveTo(p) => {
                out.push(SubPath {
                    start: p.cast(),
                    segments: Vec::new(),
                });
                continue;
            }
            PathEl::Close => continue,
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
