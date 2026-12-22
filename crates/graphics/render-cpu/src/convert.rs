// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Contract types to `kurbo`, `peniko` and `vello_cpu` types.

use crate::choices::GradientSpace;
use syrp_geom::{AffineTransform, Point, Rect};
use syrp_gfx_api::{
    BlendMode, BrushKind, BrushRef, Cap, Colour, FillRule, Join, ResamplingQuality,
};
use vello_cpu::PaintType;
use vello_cpu::color::{AlphaColor, Srgb};
use vello_cpu::kurbo::{self, Affine};
use vello_cpu::peniko::{Fill, Gradient, ImageQuality, InterpolationAlphaSpace, Mix};

/// Gradient geometry closer together than this has no direction (`vello_cpu`'s own threshold).
const DEGENERATE: f64 = 1.0e-6;

pub(crate) fn affine(t: &AffineTransform) -> Affine {
    Affine::new([t.m00, t.m10, t.m01, t.m11, t.m02, t.m12])
}

pub(crate) fn point(p: Point<f32>) -> kurbo::Point {
    kurbo::Point::new(f64::from(p.x), f64::from(p.y))
}

/// The rectangle with its far edges added in `f64`, so a huge one does not overflow.
pub(crate) fn rect(r: Rect<f32>) -> kurbo::Rect {
    let (x, y) = (f64::from(r.x()), f64::from(r.y()));
    kurbo::Rect::new(x, y, x + f64::from(r.width()), y + f64::from(r.height()))
}

pub(crate) fn colour(c: Colour) -> AlphaColor<Srgb> {
    let [r, g, b, a] = c.to_rgba();
    AlphaColor::from_rgba8(r, g, b, a)
}

pub(crate) fn fill_rule(rule: FillRule) -> Fill {
    match rule {
        FillRule::EvenOdd => Fill::EvenOdd,
        _ => Fill::NonZero,
    }
}

pub(crate) fn join(j: Join) -> kurbo::Join {
    match j {
        Join::Round => kurbo::Join::Round,
        Join::Bevel => kurbo::Join::Bevel,
        _ => kurbo::Join::Miter,
    }
}

pub(crate) fn cap(c: Cap) -> kurbo::Cap {
    match c {
        Cap::Round => kurbo::Cap::Round,
        Cap::Square => kurbo::Cap::Square,
        _ => kurbo::Cap::Butt,
    }
}

pub(crate) fn quality(q: ResamplingQuality) -> ImageQuality {
    match q {
        ResamplingQuality::Low => ImageQuality::Low,
        ResamplingQuality::Medium => ImageQuality::Medium,
        ResamplingQuality::High => ImageQuality::High,
    }
}

pub(crate) fn mix(blend: BlendMode) -> Mix {
    match blend {
        BlendMode::Multiply => Mix::Multiply,
        BlendMode::Screen => Mix::Screen,
        BlendMode::Overlay => Mix::Overlay,
        BlendMode::Darken => Mix::Darken,
        BlendMode::Lighten => Mix::Lighten,
        BlendMode::ColourDodge => Mix::ColorDodge,
        BlendMode::ColourBurn => Mix::ColorBurn,
        BlendMode::HardLight => Mix::HardLight,
        BlendMode::SoftLight => Mix::SoftLight,
        BlendMode::Difference => Mix::Difference,
        BlendMode::Exclusion => Mix::Exclusion,
        BlendMode::Hue => Mix::Hue,
        BlendMode::Saturation => Mix::Saturation,
        BlendMode::Colour => Mix::Color,
        BlendMode::Luminosity => Mix::Luminosity,
        _ => Mix::Normal,
    }
}

/// The paint for `brush`, or `None` when it paints nothing: a gradient without stops or with
/// geometry that is not finite.
///
/// A gradient whose geometry has no extent (both ends in one place, a zero radius) is past its
/// end everywhere, so it paints its last stop. `vello_cpu` would paint the first.
pub(crate) fn paint(brush: BrushRef<'_>, space: GradientSpace) -> Option<PaintType> {
    let kind = brush.kind();
    if let BrushKind::Solid(c) = kind {
        return Some(PaintType::Solid(colour(c)));
    }
    let last = brush.stops().last()?.colour();
    let same = |a: Point<f32>, b: Point<f32>| {
        let d = point(a) - point(b);
        d.x.abs() <= DEGENERATE && d.y.abs() <= DEGENERATE
    };
    let (gradient, finite, degenerate) = match kind {
        BrushKind::Linear { start, end, .. } => (
            Gradient::new_linear(point(start), point(end)),
            point(start).is_finite() && point(end).is_finite(),
            same(start, end),
        ),
        BrushKind::Radial { centre, radius, .. } => (
            Gradient::new_radial(point(centre), radius),
            point(centre).is_finite() && radius.is_finite(),
            f64::from(radius) <= DEGENERATE,
        ),
        BrushKind::TwoPointConical {
            start,
            start_radius: r0,
            end,
            end_radius: r1,
            ..
        } => (
            Gradient::new_two_point_radial(point(start), r0, point(end), r1),
            point(start).is_finite() && point(end).is_finite() && (r0 + r1).is_finite(),
            same(start, end) && f64::from((r0 - r1).abs()) <= DEGENERATE,
        ),
        _ => return None,
    };
    if !finite {
        return None;
    }
    if degenerate || brush.stops().len() == 1 {
        return Some(PaintType::Solid(colour(last)));
    }
    let stops: Vec<_> = brush
        .stops()
        .iter()
        .map(|s| (s.offset(), colour(s.colour())))
        .collect();
    let space = match space {
        GradientSpace::Premultiplied => InterpolationAlphaSpace::Premultiplied,
        GradientSpace::Straight => InterpolationAlphaSpace::Unpremultiplied,
    };
    let gradient = gradient.with_stops(stops.as_slice());
    Some(PaintType::Gradient(
        gradient.with_interpolation_alpha_space(space),
    ))
}
