// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`Extent`]: a growing bounding box that knows the difference between "nothing" and "a line",
//! which an empty `Rect` does not.

use syrp_geom::Rect;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Extent(Option<[f32; 4]>);

impl Extent {
    pub(crate) fn of(rect: Option<Rect<f32>>) -> Self {
        Self(rect.map(|r| [r.x(), r.y(), r.right(), r.bottom()]))
    }

    pub(crate) fn add(&mut self, other: Self) {
        self.0 = match (self.0, other.0) {
            (Some(a), Some(b)) => Some([
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]),
            (a, b) => a.or(b),
        };
    }

    pub(crate) fn rect(self) -> Option<Rect<f32>> {
        self.0.map(|[l, t, r, b]| Rect::from_ltrb(l, t, r, b))
    }
}
