// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Drawing that repeats a cell: tiled image fills and checkerboards.

use syrp_geom::{Rect, RectanglePlacement};
use syrp_gfx_api::{Colour, FillRule, ResamplingQuality};

use super::{Graphics, GraphicsError, Tile};
use crate::PathExt;

/// The most tiles of an image, or squares of a checkerboard, that one call records.
const MAX_TILES: f64 = 100_000.0;

/// The cells of a grid that overlap an area: from the first to one past the last.
struct Cells {
    x: core::ops::Range<i64>,
    y: core::ops::Range<i64>,
}

impl Cells {
    /// `None` if there are more than [`MAX_TILES`]. The grid starts at (0, 0).
    fn covering(area: Rect<f64>, width: f64, height: f64) -> Option<Cells> {
        // An edge within rounding noise of a grid line does not reach into the next cell.
        let range = |from: f64, to: f64, size: f64| {
            ((from / size + 1e-6).floor(), (to / size - 1e-6).ceil())
        };
        let (x0, x1) = range(area.x(), area.right(), width);
        let (y0, y1) = range(area.y(), area.bottom(), height);
        let fits = [x0, x1, y0, y1].iter().all(|v| v.abs() < 1e15);
        (fits && (x1 - x0) * (y1 - y0) <= MAX_TILES).then_some(Cells {
            x: x0 as i64..x1 as i64,
            y: y0 as i64..y1 as i64,
        })
    }

    fn iter(self) -> impl Iterator<Item = (i64, i64)> {
        self.y
            .flat_map(move |y| self.x.clone().map(move |x| (x, y)))
    }
}

impl Graphics<'_> {
    /// Fills `area` with a checkerboard of two colours, `first` in its top-left corner. The
    /// current fill is neither used nor changed. Squares without a size draw nothing. More than
    /// 100,000 squares in the clip bounds are not drawn, and [`error`](Graphics::error) says so.
    /// ```
    /// use syrp_geom::Rect;
    /// use syrp_gfx::{Graphics, colours};
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = Graphics::new(&mut list, Rect::new(0, 0, 90, 90));
    /// g.fill_checker_board(Rect::new(0.0, 0.0, 50.0, 50.0), 8.0, 8.0, colours::WHITE, colours::GREY);
    /// drop(g);
    /// assert_eq!(list.len(), 2); // one path per colour
    /// ```
    #[doc(alias = "fillCheckerBoard")]
    pub fn fill_checker_board(
        &mut self,
        area: Rect<f32>,
        check_width: f32,
        check_height: f32,
        first: Colour,
        second: Colour,
    ) {
        let visible = area.intersection(&self.clip_bounds());
        if visible.is_empty() || !(check_width > 0.0 && check_height > 0.0) {
            return;
        }
        let (w, h) = (f64::from(check_width), f64::from(check_height));
        let wide: Rect<f64> = visible.cast();
        let (x, y) = (f64::from(area.x()), f64::from(area.y()));
        for (parity, colour) in [(0, first), (1, second)] {
            let Some(cells) = Cells::covering(wide.translated(-x, -y), w, h) else {
                self.fail(GraphicsError::TooManyTiles);
                return;
            };
            self.path.clear();
            self.path.set_fill_rule(FillRule::NonZero);
            for (i, j) in cells
                .iter()
                .filter(|(i, j)| (i + j).rem_euclid(2) == parity)
            {
                let cell = Rect::new(x + i as f64 * w, y + j as f64 * h, w, h);
                self.path.add_rectangle(cell.intersection(&area.cast()));
            }
            if !self.path.is_empty() {
                self.list.fill_path(&self.path, colour);
            }
        }
    }

    /// Covers a shape with copies of an image: `clip` pushes the shape as one clip scope, and
    /// `bounds` contains it.
    pub(super) fn fill_with_tiles(
        &mut self,
        tile: Tile,
        bounds: Rect<f32>,
        clip: impl FnOnce(&mut Self),
    ) {
        let visible: Rect<f64> = bounds.intersection(&self.clip_bounds()).cast();
        let Some(back) = tile.transform.inverted() else {
            return;
        };
        if visible.is_empty() || tile.opacity <= 0.0 {
            return;
        }
        let (w, h) = (f64::from(tile.width), f64::from(tile.height));
        let Some(cells) = Cells::covering(back.transform_rect(visible), w, h) else {
            return self.fail(GraphicsError::TooManyTiles);
        };
        clip(self);
        self.with_opacity(tile.opacity, |g| {
            let moved = !tile.transform.is_identity();
            if moved {
                g.list.push_transform(tile.transform);
            }
            for (i, j) in cells.iter() {
                let dest = Rect::new(i as f64 * w, j as f64 * h, w, h);
                let stretch = RectanglePlacement::STRETCH_TO_FIT;
                g.list
                    .draw_image(tile.image, dest, stretch, ResamplingQuality::Medium);
            }
            if moved {
                g.list.pop();
            }
        });
        self.list.pop();
    }

    pub(super) fn fail(&mut self, error: GraphicsError) {
        self.error.get_or_insert(error);
    }
}
