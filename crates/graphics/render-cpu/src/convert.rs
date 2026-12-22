// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Contract types to `kurbo`, `peniko` and `vello_cpu` types.

use syrp_geom::{AffineTransform, Point, Rect};
use syrp_gfx_api::{BlendMode, Colour, FillRule};
use vello_cpu::color::{AlphaColor, Srgb};
use vello_cpu::kurbo::{self, Affine};
use vello_cpu::peniko::{Fill, Mix};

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
