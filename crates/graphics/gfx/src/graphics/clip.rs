// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Tracking the transform and the bounds of the clip region, without a renderer.

use syrp_geom::{AffineTransform, Rect};

/// The current transform and the bounds of the clip region, held in the space the context
/// started in, where every clip can be intersected exactly.
#[derive(Clone, Copy, Debug)]
pub(super) struct Clip {
    bounds: Rect<f64>,
    to_base: AffineTransform,
}

impl Clip {
    pub(super) fn new(bounds: Rect<f64>) -> Self {
        Clip {
            bounds,
            to_base: AffineTransform::IDENTITY,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.bounds.is_empty() || self.to_base.is_singular()
    }

    /// The bounds in user space.
    pub(super) fn user_bounds(&self) -> Rect<f32> {
        if self.is_empty() {
            return Rect::default();
        }
        let back = self.to_base.inverted();
        back.map_or(Rect::default(), |t| t.transform_rect(self.bounds).cast())
    }

    pub(super) fn transform(&mut self, t: &AffineTransform) {
        self.to_base = t.followed_by(&self.to_base);
    }

    /// The map from user space to the starting space.
    pub(super) fn transform_to_base(self) -> AffineTransform {
        self.to_base
    }

    pub(super) fn intersects(&self, area: Rect<f64>) -> bool {
        !self.is_empty() && self.bounds.intersects(&self.to_base.transform_rect(area))
    }

    /// Keeps what is inside `area`.
    pub(super) fn reduce(&mut self, area: Rect<f64>) {
        self.reduce_to_any([area]);
    }

    /// Keeps what is inside any of `areas`.
    pub(super) fn reduce_to_any(&mut self, areas: impl IntoIterator<Item = Rect<f64>>) {
        let (bounds, t) = (self.bounds, self.to_base);
        self.bounds = areas.into_iter().fold(Rect::default(), |all, area| {
            all.union(&bounds.intersection(&t.transform_rect(area)))
        });
    }

    /// Keeps what is inside a rectangle that is already in the starting space.
    pub(super) fn reduce_in_base(&mut self, area: Rect<f64>) {
        self.bounds = self.bounds.intersection(&area);
    }

    /// Removes `area`. The bounds shrink only if it covers one whole side of them, or all.
    pub(super) fn exclude(&mut self, area: Rect<f64>) {
        if !keeps_rects_upright(&self.to_base) {
            return;
        }
        let b = self.bounds;
        let hole = b.intersection(&self.to_base.transform_rect(area));
        if hole.is_empty() {
            return;
        }
        let rest = [
            Rect::from_ltrb(b.x(), b.y(), b.right(), hole.y()),
            Rect::from_ltrb(b.x(), hole.bottom(), b.right(), b.bottom()),
            Rect::from_ltrb(b.x(), b.y(), hole.x(), b.bottom()),
            Rect::from_ltrb(hole.right(), b.y(), b.right(), b.bottom()),
        ];
        self.bounds = rest.iter().fold(Rect::default(), |all, r| all.union(r));
    }
}

/// Whether horizontal and vertical lines stay horizontal and vertical (or swap). A rotation by a
/// quarter turn has cosines that are not quite 0, so this allows for rounding.
fn keeps_rects_upright(t: &AffineTransform) -> bool {
    let largest = t
        .m00
        .abs()
        .max(t.m01.abs())
        .max(t.m10.abs())
        .max(t.m11.abs());
    let zero = |v: f64| v.abs() <= largest * 1e-12;
    (zero(t.m01) && zero(t.m10)) || (zero(t.m00) && zero(t.m11))
}
