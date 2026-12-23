// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Turning SVG paint into fills: only colours so far.

use syrp_gfx::FillType;
use syrp_gfx_api::Colour;
use usvg::Paint;

use super::{Losses, SvgLoss};

/// The fill for `paint`, or `None` if it cannot be shown.
pub(super) fn painted(paint: &Paint, opacity: f32, losses: &Losses) -> Option<FillType> {
    let lost = match paint {
        Paint::Color(c) => {
            let colour = Colour::from_rgba(c.red, c.green, c.blue, 255);
            return Some(FillType::from_colour(colour).with_opacity(opacity));
        }
        Paint::LinearGradient(_) | Paint::RadialGradient(_) => SvgLoss::Gradient,
        Paint::Pattern(_) => SvgLoss::Pattern,
    };
    losses.add(lost);
    None
}
