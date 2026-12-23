// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Turning SVG paint into fills: colours, and gradients with their transforms and spread modes.

use syrp_geom::{AffineTransform, Point, Rect};
use syrp_gfx::{ColourGradient, FillType};
use syrp_gfx_api::Colour;
use usvg::{BaseGradient, ColorInterpolation, LinearGradient, Paint, RadialGradient, SpreadMethod};

use super::convert::affine;
use super::{Losses, SvgLoss};

type P = Point<f64>;

/// A repeating gradient is written out for at most this many repeats.
const MAX_REPEATS: f64 = 64.0;

/// A fill, and the transform to put around the shape if the fill is not in the shape's own
/// coordinates.
pub(super) struct Painted {
    pub(super) fill: FillType,
    pub(super) around: Option<AffineTransform>,
}

/// The fill for `paint` on a shape that covers `area`, or `None` if it cannot be shown.
pub(super) fn painted(
    paint: &Paint,
    opacity: f32,
    area: Rect<f32>,
    losses: &Losses,
) -> Option<Painted> {
    let (gradient, around) = match paint {
        Paint::Color(c) => {
            let colour = Colour::from_rgba(c.red, c.green, c.blue, 255);
            let fill = FillType::from_colour(colour).with_opacity(opacity);
            return Some(Painted { fill, around: None });
        }
        Paint::LinearGradient(g) => (linear(g, area, losses), None),
        Paint::RadialGradient(g) => radial(g, area, losses)?,
        Paint::Pattern(_) => {
            losses.add(SvgLoss::Pattern);
            return None;
        }
    };
    let fill = FillType::from_gradient(gradient).with_opacity(opacity);
    Some(Painted { fill, around })
}

fn corners(area: Rect<f32>) -> [P; 4] {
    let r: Rect<f64> = area.cast();
    let (x, y) = ([r.x(), r.right()], [r.y(), r.bottom()]);
    [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(i, j)| Point::new(x[i], y[j]))
}

/// The stops, with their proportions as given.
fn stops(gradient: &BaseGradient, losses: &Losses) -> Vec<(f32, Colour)> {
    if gradient.color_interpolation() == ColorInterpolation::LinearRGB {
        losses.add(SvgLoss::GradientColourSpace);
    }
    let stops = gradient.stops().iter().map(|stop| {
        let (c, alpha) = (stop.color(), stop.opacity().to_u8());
        let colour = Colour::from_rgba(c.red, c.green, c.blue, alpha);
        (stop.offset().get(), colour)
    });
    stops.collect()
}

/// Writes out the repeats from period `from` to period `to` as one long list of stops.
fn repeated(stops: &[(f32, Colour)], reflect: bool, from: i32, to: i32) -> Vec<(f32, Colour)> {
    let count = (to - from) as f32;
    let mut out = Vec::new();
    for period in from..to {
        let start = (period - from) as f32;
        if reflect && period.rem_euclid(2) == 1 {
            let turned = stops.iter().rev().map(|&(o, c)| (1.0 - o, c));
            out.extend(turned.map(|(o, c)| ((start + o) / count, c)));
        } else {
            out.extend(stops.iter().map(|&(o, c)| ((start + o) / count, c)));
        }
        // Up to the next repeat, the last colour goes on and the first one has begun.
        let ends = [out.last().copied(), stops.first().copied()];
        let ends = if reflect { [ends[0], ends[0]] } else { ends };
        out.extend(
            ends.into_iter()
                .flatten()
                .map(|(_, c)| ((start + 1.0) / count, c)),
        );
    }
    // What would begin the period after the last one.
    out.pop();
    out
}

/// `new` makes the gradient from its first and last colour; the stops then replace those.
fn with_stops(
    stops: &[(f32, Colour)],
    new: impl FnOnce(Colour, Colour) -> ColourGradient,
) -> ColourGradient {
    let end = |stop: Option<&(f32, Colour)>| stop.map_or(Colour::TRANSPARENT, |s| s.1);
    let mut gradient = new(end(stops.first()), end(stops.last()));
    while gradient.remove_colour(0) {}
    for &(proportion, colour) in stops {
        gradient.add_colour(proportion, colour);
    }
    gradient
}

/// The whole periods that cover `low` to `high`, unless there are too many.
fn periods(low: f64, high: f64) -> Option<(i32, i32)> {
    let (from, to) = (low.floor(), high.ceil().max(low.floor() + 1.0));
    let few = from.abs() < 1.0e6 && to - from <= MAX_REPEATS;
    few.then_some((from as i32, to as i32))
}

fn linear(g: &LinearGradient, area: Rect<f32>, losses: &Losses) -> ColourGradient {
    let transform = affine(g.transform());
    let at = |x: f32, y: f32| transform.transform_point(Point::new(x, y).cast::<f64>());
    let (start, end) = (at(g.x1(), g.y1()), at(g.x2(), g.y2()));
    // Colours are constant along lines at a right angle to the gradient. A skew or an uneven
    // scale turns those lines, and the end point moves to where the angle is right again.
    let (dx, dy) = (g.x2() - g.x1(), g.y2() - g.y1());
    let along = at(g.x1() - dy, g.y1() + dx) - start;
    let normal: P = Point::new(along.y, -along.x);
    let square = normal.x * normal.x + normal.y * normal.y;
    let project = |v: P| (v.x * normal.x + v.y * normal.y) / square;
    let mut end = if square > 0.0 {
        let k = project(end - start);
        start + Point::new(normal.x * k, normal.y * k)
    } else {
        end
    };
    let mut start = start;
    let mut stops = stops(g, losses);
    if g.spread_method() != SpreadMethod::Pad {
        let axis = end - start;
        let length = axis.x * axis.x + axis.y * axis.y;
        let t = corners(area).map(|p| ((p - start).x * axis.x + (p - start).y * axis.y) / length);
        let low = t.iter().copied().fold(f64::INFINITY, f64::min);
        let high = t.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        if let Some((from, to)) = periods(low, high) {
            stops = repeated(&stops, g.spread_method() == SpreadMethod::Reflect, from, to);
            let point = |k: i32| {
                let k = f64::from(k);
                start + Point::new(axis.x * k, axis.y * k)
            };
            (start, end) = (point(from), point(to));
        } else {
            losses.add(SvgLoss::GradientSpread);
        }
    }
    with_stops(&stops, |a, b| {
        ColourGradient::linear(a, start.cast(), b, end.cast())
    })
}

fn radial(
    g: &RadialGradient,
    area: Rect<f32>,
    losses: &Losses,
) -> Option<(ColourGradient, Option<AffineTransform>)> {
    let transform = affine(g.transform());
    if (g.fx(), g.fy()) != (g.cx(), g.cy()) {
        losses.add(SvgLoss::FocalPoint);
    }
    let centre: P = Point::new(g.cx(), g.cy()).cast();
    let (mut radius, inner) = (f64::from(g.r().get()), g.fr().get() / g.r().get());
    let mut stops = stops(g, losses);
    if g.spread_method() != SpreadMethod::Pad {
        let back = transform.inverted()?;
        let distance = |p: P| back.transform_point(p).distance_from(centre);
        let furthest = corners(area).map(distance).into_iter().fold(0.0, f64::max);
        match periods(0.0, furthest / radius) {
            Some((from, to)) if inner <= 0.0 => {
                stops = repeated(&stops, g.spread_method() == SpreadMethod::Reflect, from, to);
                radius *= f64::from(to);
            }
            _ => losses.add(SvgLoss::GradientSpread),
        }
    }
    if inner > 0.0 {
        // The first colour starts at the edge of the inner circle.
        let inner = inner.min(1.0);
        for stop in &mut stops {
            stop.0 = inner + stop.0 * (1.0 - inner);
        }
    }
    let gradient = |centre: P, edge: P| {
        with_stops(&stops, |a, b| {
            ColourGradient::radial(a, centre.cast(), b, edge.cast())
        })
    };
    let edge = centre + Point::new(radius, 0.0);
    // A gradient is a circle here. Where the transform makes it an ellipse, the shape is drawn
    // in the gradient's coordinates, with the transform around it.
    if keeps_circles(&transform) {
        let moved = |p| transform.transform_point(p);
        Some((gradient(moved(centre), moved(edge)), None))
    } else {
        transform.inverted()?;
        Some((gradient(centre, edge), Some(transform)))
    }
}

fn keeps_circles(transform: &AffineTransform) -> bool {
    let o: P = transform.transform_point(Point::new(0.0, 0.0));
    let x = transform.transform_point(Point::new(1.0, 0.0)) - o;
    let y = transform.transform_point(Point::new(0.0, 1.0)) - o;
    let (xx, yy) = (x.x * x.x + x.y * x.y, y.x * y.x + y.y * y.y);
    let slack = 1.0e-4 * xx.max(yy);
    (xx - yy).abs() <= slack && (x.x * y.x + x.y * y.y).abs() <= slack
}
