// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Cutting a path by distance: [`dashed`], and the shafts of arrows.

use syrp_geom::{AffineTransform, Point};
use syrp_gfx_api::{Path, PathView};

use crate::path::segments::{Segment, SubPath, subpaths};
use crate::path::{PathQuery, TOLERANCE_FOR_MEASUREMENT, line_count};

type P = Point<f64>;

/// Above this many dashes the path is drawn solid.
const MAX_DASHES: f64 = 1.0e6;

/// Splits `path`, moved by `transform`, into the dashes of a pattern: `lengths` alternate on and
/// off along each subpath, starting `offset` into the pattern. Curves stay curves, and every
/// dash is an open subpath, ready for [`stroke_to_path`](super::stroke_to_path) (which does all
/// this itself for a [`Stroke`](syrp_gfx_api::Stroke) that has dashes).
///
/// A positive offset moves the pattern towards the start of the path, so 20 into a pattern of
/// `[20, 10]` starts with the gap. The pattern carries on from the end of one subpath to the
/// start of the next. An odd number of lengths swaps on and off at each repeat. A length of 0
/// that is "on" gives a dash without length, which round and square caps draw as a dot.
///
/// The whole path is returned solid if no length is above 0, or if covering it would take more
/// than a million dashes. `tolerance` bounds the error of measuring along curves; one that is
/// not above 0 means [`TOLERANCE_FOR_MEASUREMENT`].
/// ```
/// use syrp_geom::{AffineTransform, Point};
/// use syrp_gfx::dashed;
/// let mut line = syrp_gfx_api::Path::new();
/// line.line_to(50.0, 0.0);
/// let dashes = dashed(&line, &[20.0, 10.0], 20.0, &AffineTransform::IDENTITY, 0.1);
/// let x: Vec<f32> = dashes.as_view().points().iter().map(|p| p.x).collect();
/// assert_eq!(x, [10.0, 30.0, 40.0, 50.0]);
/// ```
#[doc(alias = "createDashedStroke")]
pub fn dashed<'p>(
    path: impl Into<PathView<'p>>,
    lengths: &[f32],
    offset: f32,
    transform: &AffineTransform,
    tolerance: f32,
) -> Path {
    let moved = path.into().transformed(transform);
    let subs = subpaths(moved.as_view());
    let tracks: Vec<Track> = subs.iter().map(|s| Track::new(s, tolerance)).collect();
    let total: f64 = tracks.iter().map(|t| t.length).sum();
    let Some(mut pattern) = Pattern::new(lengths, offset, total) else {
        return moved;
    };
    let mut out = Path::new();
    for (sub, track) in subs.iter().zip(&tracks) {
        if track.length > 0.0 {
            pattern.run(track.length, |from, to| {
                track.cut(from, to).inspect(|dash| dash.record(&mut out));
            });
        } else if pattern.is_on() && (sub.closed || !sub.segments.is_empty()) {
            sub.record(&mut out);
        }
    }
    out
}

/// Where we are in a repeating on/off pattern.
pub(crate) struct Pattern<'a> {
    lengths: &'a [f32],
    /// How many lengths are behind us; even is on.
    index: usize,
    left: f64,
}

impl<'a> Pattern<'a> {
    /// `None` if a path of length `total` should be drawn solid.
    fn new(lengths: &'a [f32], offset: f32, total: f64) -> Option<Self> {
        let mut pattern = Pattern::starting_at(lengths, 0, total)?;
        let sum: f64 = lengths.iter().map(|l| usable(*l)).sum();
        let period = if lengths.len().is_multiple_of(2) {
            sum
        } else {
            2.0 * sum
        };
        let offset = if offset.is_finite() {
            f64::from(offset)
        } else {
            0.0
        };
        let mut skip = if period.is_finite() {
            offset.rem_euclid(period)
        } else {
            offset.max(0.0)
        };
        while skip > 0.0 && skip >= pattern.left {
            skip -= pattern.left;
            pattern.advance();
        }
        pattern.left -= skip;
        Some(pattern)
    }

    /// The pattern from the beginning of the length at `index`, or `None` if a path of length
    /// `total` should be drawn solid.
    pub(crate) fn starting_at(lengths: &'a [f32], index: usize, total: f64) -> Option<Self> {
        let sum: f64 = lengths.iter().map(|l| usable(*l)).sum();
        let dashes = total / sum * lengths.len() as f64;
        if sum <= 0.0 || !total.is_finite() || dashes > MAX_DASHES {
            return None;
        }
        // Twice the list is a whole number of on/off pairs, whatever its length.
        let index = index % (2 * lengths.len());
        let left = usable(lengths[index % lengths.len()]);
        Some(Pattern {
            lengths,
            index,
            left,
        })
    }

    fn advance(&mut self) {
        self.index += 1;
        self.left = usable(self.lengths[self.index % self.lengths.len()]);
    }

    fn is_on(&self) -> bool {
        self.index.is_multiple_of(2)
    }

    /// Follows the pattern for `length`, reporting each stretch that is on.
    pub(crate) fn run(&mut self, length: f64, mut on: impl FnMut(f64, f64)) {
        let mut at = 0.0;
        while at < length {
            let to = at + self.left;
            if self.is_on() {
                on(at, to.min(length));
            }
            if to > length {
                self.left = to - length;
                return;
            }
            at = to;
            self.advance();
        }
    }
}

/// Negative and NaN lengths count as 0.
fn usable(length: f32) -> f64 {
    f64::from(length.max(0.0))
}

/// A segment with the distances along the path at equal steps of its `t`.
struct Piece {
    from: P,
    segment: Segment,
    distances: Vec<f64>,
}

impl Piece {
    fn end(&self) -> f64 {
        self.distances[self.distances.len() - 1]
    }

    /// The `t` at `distance` along the path.
    fn t_at(&self, distance: f64) -> f64 {
        let steps = self.distances.len() - 1;
        let i = self
            .distances
            .partition_point(|d| *d <= distance)
            .clamp(1, steps);
        let (a, b) = (self.distances[i - 1], self.distances[i]);
        let part = if b > a {
            ((distance - a) / (b - a)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        ((i - 1) as f64 + part) / steps as f64
    }
}

/// A subpath measured along its length, with the closing line of a closed one made explicit.
pub(super) struct Track {
    pieces: Vec<Piece>,
    pub(super) length: f64,
}

impl Track {
    pub(super) fn new(sub: &SubPath, tolerance: f32) -> Track {
        let tolerance = if tolerance > 0.0 {
            tolerance
        } else {
            TOLERANCE_FOR_MEASUREMENT
        };
        let mut pieces = Vec::new();
        let (mut from, mut length) = (sub.start, 0.0);
        let close = sub.closed.then_some(Segment::Line(sub.start));
        for segment in sub.segments.iter().copied().chain(close) {
            let steps = line_count(from, segment, f64::from(tolerance) * 0.4);
            let (mut at, begin) = (from, length);
            let mut distances = vec![length];
            for i in 1..=steps {
                let p = segment.point_at(from, f64::from(i) / f64::from(steps));
                length += at.distance_from(p);
                distances.push(length);
                at = p;
            }
            if length > begin {
                pieces.push(Piece {
                    from,
                    segment,
                    distances,
                });
            }
            from = segment.end();
        }
        Track { pieces, length }
    }

    /// The part between two distances as an open subpath. `None` on a track without length.
    pub(super) fn cut(&self, from: f64, to: f64) -> Option<SubPath> {
        let last = self.pieces.len().checked_sub(1)?;
        let first = self.pieces.partition_point(|p| p.end() <= from).min(last);
        let mut start = None;
        let mut segments = Vec::new();
        for piece in &self.pieces[first..] {
            let (a, b) = (
                piece.t_at(from.max(piece.distances[0])),
                piece.t_at(to.min(piece.end())),
            );
            let (begin, segment) = piece.segment.part(piece.from, a, b);
            start = start.or(Some(begin));
            segments.push(segment);
            if to <= piece.end() {
                break;
            }
        }
        Some(SubPath {
            start: start?,
            segments,
            closed: false,
        })
    }
}
