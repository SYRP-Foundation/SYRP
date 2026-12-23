// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The shape and image drawing calls of [`Graphics`].

use syrp_geom::{AffineTransform, Coord, Line, Rect, RectList, RectanglePlacement};
use syrp_gfx_api::{
    BlendMode, FillRule, FontHandle, Glyph, ImageHandle, Path, PathView, ResamplingQuality, Stroke,
    StrokeRef,
};

use super::{Graphics, GraphicsError, Paint};
use crate::stroke::Pattern;
use crate::{PathExt, TOLERANCE_FOR_MEASUREMENT, stroke_to_path};

impl Graphics<'_> {
    /// Fills a rectangle with the current fill.
    /// ```
    /// use syrp_geom::Rect;
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 9, 9));
    /// g.fill_rect(Rect::new(1, 1, 2, 2));
    /// g.fill_rect(Rect::new(0.5, 0.5, 2.0, 2.0));
    /// drop(g);
    /// assert_eq!(list.len(), 2);
    /// ```
    #[doc(alias = "fillRect")]
    pub fn fill_rect<T: Coord>(&mut self, rect: Rect<T>) {
        if self.is_clip_empty() {
            return;
        }
        match &self.state.paint {
            Paint::Solid(c) => self.list.fill_rect(rect, *c),
            Paint::Gradient(b) => self.list.fill_rect(rect, &**b),
            Paint::Tiled(tile) => {
                let tile = *tile;
                self.fill_with_tiles(tile, rect.cast(), |g| g.list.push_clip_rect(rect));
            }
        }
    }

    /// Fills every rectangle of a list with the current fill.
    /// ```
    /// use syrp_geom::{Rect, RectList};
    /// let mut rects = RectList::from_rect(Rect::new(0, 0, 2, 2));
    /// rects.add(Rect::new(5, 5, 2, 2));
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 9, 9)).fill_rect_list(&rects);
    /// assert_eq!(list.len(), 2);
    /// ```
    #[doc(alias = "fillRectList")]
    pub fn fill_rect_list<T: Coord>(&mut self, rects: &RectList<T>) {
        for r in rects {
            self.fill_rect(*r);
        }
    }

    /// Draws the outline of a rectangle with lines that lie inside it. Lines that meet in the
    /// middle fill it.
    /// ```
    /// use syrp_geom::Rect;
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 90, 90));
    /// g.draw_rect(Rect::new(10, 10, 20, 20), 1);
    /// drop(g);
    /// assert_eq!(list.len(), 1);
    /// ```
    #[doc(alias = "drawRect")]
    pub fn draw_rect<T: Coord>(&mut self, rect: Rect<T>, thickness: T) {
        if thickness > T::ZERO {
            let inner = rect.reduced(thickness, thickness);
            if inner.is_empty() {
                return self.fill_rect(rect);
            }
            self.fill_shape(|p| {
                p.set_fill_rule(FillRule::EvenOdd);
                p.add_rectangle(rect);
                p.add_rectangle(inner);
            });
        }
    }

    /// Fills a rectangle with round corners, as [`PathExt::add_rounded_rectangle`] makes it.
    /// ```
    /// use syrp_geom::Rect;
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 90, 90));
    /// g.fill_rounded_rectangle(Rect::new(10.0, 10.0, 20.0, 20.0), 4.0);
    /// ```
    #[doc(alias = "fillRoundedRectangle")]
    pub fn fill_rounded_rectangle<T: Coord>(&mut self, rect: Rect<T>, corner_size: f32) {
        self.fill_shape(|p| p.add_rounded_rectangle(rect, corner_size));
    }

    /// Draws the outline of a rectangle with round corners. The line is centred on the edge.
    /// ```
    /// use syrp_geom::Rect;
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 90, 90));
    /// g.draw_rounded_rectangle(Rect::new(10.0, 10.0, 20.0, 20.0), 4.0, 1.0);
    /// ```
    #[doc(alias = "drawRoundedRectangle")]
    pub fn draw_rounded_rectangle<T: Coord>(
        &mut self,
        rect: Rect<T>,
        corner_size: f32,
        thickness: f32,
    ) {
        self.stroke_shape(thickness, |p| p.add_rounded_rectangle(rect, corner_size));
    }

    /// Fills the ellipse that fits `area`.
    /// ```
    /// use syrp_geom::Rect;
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 90, 90));
    /// g.fill_ellipse(Rect::new(10.0, 10.0, 20.0, 20.0));
    /// ```
    #[doc(alias = "fillEllipse")]
    pub fn fill_ellipse<T: Coord>(&mut self, area: Rect<T>) {
        self.fill_shape(|p| p.add_ellipse(area));
    }

    /// Draws the outline of the ellipse that fits `area`. The line is centred on the edge.
    /// ```
    /// use syrp_geom::Rect;
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 90, 90));
    /// g.draw_ellipse(Rect::new(10.0, 10.0, 20.0, 20.0), 2.0);
    /// ```
    #[doc(alias = "drawEllipse")]
    pub fn draw_ellipse<T: Coord>(&mut self, area: Rect<T>, thickness: f32) {
        self.stroke_shape(thickness, |p| p.add_ellipse(area));
    }

    /// Draws a straight line `thickness` wide, with flat ends. For horizontal and vertical
    /// lines, [`fill_rect`](Graphics::fill_rect) is cheaper.
    /// ```
    /// use syrp_geom::{Line, Point, Rect};
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 90, 90));
    /// g.draw_line(Line::new(Point::new(0.0, 0.0), Point::new(50.0, 30.0)), 1.0);
    /// ```
    #[doc(alias = "drawLine")]
    pub fn draw_line(&mut self, line: Line<f32>, thickness: f32) {
        self.fill_shape(|p| {
            if thickness > 0.0 {
                p.add_line_segment(line, thickness);
            }
        });
    }

    /// Draws a straight line as dashes: `lengths` alternate on and off, beginning with the one
    /// at `first_index` (an odd index begins with a gap). The line is solid if no length is
    /// above 0, or if it would take more than a million dashes.
    /// ```
    /// use syrp_geom::{Line, Point, Rect};
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 90, 90));
    /// let line = Line::new(Point::new(0.0, 0.0), Point::new(50.0, 30.0));
    /// g.draw_dashed_line(line, &[4.0, 5.0], 1.0, 0);
    /// ```
    #[doc(alias = "drawDashedLine")]
    pub fn draw_dashed_line(
        &mut self,
        line: Line<f32>,
        lengths: &[f32],
        thickness: f32,
        first_index: usize,
    ) {
        let length = line.length();
        let Some(mut pattern) = Pattern::starting_at(lengths, first_index, length) else {
            return self.draw_line(line, thickness);
        };
        self.fill_shape(|p| {
            if thickness > 0.0 {
                pattern.run(length, |from, to| {
                    let dash = Line::new(line.point_along(from), line.point_along(to));
                    p.add_line_segment(dash, thickness);
                });
            }
        });
    }

    /// Draws a line that ends in an arrowhead, as [`PathExt::add_arrow`] makes it.
    /// ```
    /// use syrp_geom::{Line, Point, Rect};
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 90, 90));
    /// g.draw_arrow(Line::new(Point::new(0.0, 0.0), Point::new(50.0, 30.0)), 2.0, 8.0, 10.0);
    /// ```
    #[doc(alias = "drawArrow")]
    pub fn draw_arrow(
        &mut self,
        line: Line<f32>,
        thickness: f32,
        head_width: f32,
        head_length: f32,
    ) {
        self.fill_shape(|p| p.add_arrow(line, thickness, head_width, head_length));
    }

    /// Fills the row of pixels `y` from `left` to `right`, which can lie inside a pixel. Nothing
    /// if `right` is not above `left`.
    /// ```
    /// use syrp_geom::Rect;
    /// use syrp_gfx_api::Op;
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 90, 90)).draw_horizontal_line(3, 1.5, 9.0);
    /// let Some(Op::FillRect { rect, .. }) = list.get(0) else { panic!() };
    /// assert_eq!(rect, Rect::new(1.5, 3.0, 7.5, 1.0));
    /// ```
    #[doc(alias = "drawHorizontalLine")]
    pub fn draw_horizontal_line(&mut self, y: i32, left: f32, right: f32) {
        if right > left {
            self.fill_rect(Rect::new(left, y as f32, right - left, 1.0));
        }
    }

    /// Fills the column of pixels `x` from `top` to `bottom`, which can lie inside a pixel.
    /// Nothing if `bottom` is not above `top`.
    /// ```
    /// use syrp_geom::Rect;
    /// use syrp_gfx_api::Op;
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 90, 90)).draw_vertical_line(3, 1.5, 9.0);
    /// let Some(Op::FillRect { rect, .. }) = list.get(0) else { panic!() };
    /// assert_eq!(rect, Rect::new(3.0, 1.5, 1.0, 7.5));
    /// ```
    #[doc(alias = "drawVerticalLine")]
    pub fn draw_vertical_line(&mut self, x: i32, top: f32, bottom: f32) {
        if bottom > top {
            self.fill_rect(Rect::new(x as f32, top, 1.0, bottom - top));
        }
    }

    /// Fills `path`, moved by `transform`, with the current fill. The transform does not move a
    /// gradient or a tiled image.
    /// ```
    /// use syrp_geom::{AffineTransform, Rect};
    /// use syrp_gfx::{Graphics, PathExt};
    /// let mut star = syrp_gfx_api::Path::new();
    /// star.add_star(syrp_geom::Point::new(0.0, 0.0), 5, 4.0, 10.0, 0.0);
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = Graphics::new(&mut list, Rect::new(0, 0, 90, 90));
    /// g.fill_path(&star, &AffineTransform::translation(20.0, 20.0));
    /// ```
    #[doc(alias = "fillPath")]
    pub fn fill_path<'p>(&mut self, path: impl Into<PathView<'p>>, transform: &AffineTransform) {
        self.with_moved_path(path.into(), transform, Self::fill_view);
    }

    /// Draws the outline of `path`, moved by `transform`, with the current fill. The transform
    /// moves the points only: the line keeps the width that `stroke` gives it.
    /// ```
    /// use syrp_geom::{AffineTransform, Rect};
    /// use syrp_gfx::{Graphics, PathExt};
    /// use syrp_gfx_api::{Path, Stroke};
    /// let mut path = Path::new();
    /// path.add_ellipse(Rect::new(0, 0, 10, 10));
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = Graphics::new(&mut list, Rect::new(0, 0, 90, 90));
    /// g.stroke_path(&path, &Stroke::new(2.0), &AffineTransform::scale(4.0, 2.0));
    /// ```
    #[doc(alias = "strokePath")]
    pub fn stroke_path<'p, 's>(
        &mut self,
        path: impl Into<PathView<'p>>,
        stroke: impl Into<StrokeRef<'s>>,
        transform: &AffineTransform,
    ) {
        let stroke = stroke.into();
        self.with_moved_path(path.into(), transform, |g, path| {
            g.stroke_view(path, stroke);
        });
    }

    /// Draws a whole image into `dest`, as `placement` fits it, blended with the current
    /// [opacity](Graphics::set_opacity). The renderer looks the handle up.
    /// ```
    /// use syrp_geom::{Rect, RectanglePlacement};
    /// use syrp_gfx_api::{ImageHandle, ResamplingQuality};
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 90, 90));
    /// let (image, area) = (ImageHandle::from_raw(1), Rect::new(10, 10, 40, 40));
    /// g.draw_image(image, area, RectanglePlacement::STRETCH_TO_FIT, ResamplingQuality::High);
    /// ```
    #[doc(alias = "drawImage")]
    #[doc(alias = "drawImageWithin")]
    #[doc(alias = "drawImageAt")]
    pub fn draw_image<T: Coord>(
        &mut self,
        image: ImageHandle,
        dest: Rect<T>,
        placement: RectanglePlacement,
        quality: ResamplingQuality,
    ) {
        if self.is_clip_empty() {
            return;
        }
        let opacity = self.state.opacity;
        self.with_opacity(opacity, |g| {
            g.list.draw_image(image, dest, placement, quality);
        });
    }

    /// Draws glyphs of one font with the current fill. `size` is the height of the font's em, and
    /// each [`Glyph`] says where its baseline starts. The renderer looks the font up.
    ///
    /// Glyphs cannot be filled with a tiled image: that draws nothing and sets
    /// [`error`](Graphics::error).
    /// ```
    /// use syrp_geom::{Point, Rect};
    /// use syrp_gfx_api::{FontHandle, Glyph};
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 90, 90));
    /// g.draw_glyphs(FontHandle::from_raw(1), 14.0, &[Glyph::new(5, Point::new(10.0, 20.0))]);
    /// drop(g);
    /// assert_eq!(list.len(), 1);
    /// ```
    #[doc(alias = "drawGlyphs")]
    pub fn draw_glyphs(&mut self, font: FontHandle, size: f32, glyphs: &[Glyph]) {
        if self.is_clip_empty() || glyphs.is_empty() {
            return;
        }
        match &self.state.paint {
            Paint::Solid(c) => self.list.draw_glyphs(font, size, glyphs, *c),
            Paint::Gradient(b) => self.list.draw_glyphs(font, size, glyphs, &**b),
            Paint::Tiled(_) => self.fail(GraphicsError::TiledGlyphs),
        }
    }

    /// Builds a shape in the reused path and fills it.
    fn fill_shape(&mut self, build: impl FnOnce(&mut Path)) {
        self.with_shape(build, Self::fill_view);
    }

    fn stroke_shape(&mut self, thickness: f32, build: impl FnOnce(&mut Path)) {
        self.with_shape(build, |g, path| {
            if thickness > 0.0 {
                g.stroke_view(path, Stroke::new(thickness).as_view());
            }
        });
    }

    fn with_shape(
        &mut self,
        build: impl FnOnce(&mut Path),
        f: impl FnOnce(&mut Self, PathView<'_>),
    ) {
        let mut path = std::mem::take(&mut self.path);
        path.clear();
        path.set_fill_rule(FillRule::NonZero);
        build(&mut path);
        f(self, path.as_view());
        self.path = path;
    }

    fn fill_view(&mut self, path: PathView<'_>) {
        if self.is_clip_empty() || path.verbs().is_empty() {
            return;
        }
        match &self.state.paint {
            Paint::Solid(c) => self.list.fill_path(path, *c),
            Paint::Gradient(b) => self.list.fill_path(path, &**b),
            Paint::Tiled(tile) => {
                let (tile, bounds) = (*tile, path.bounds().unwrap_or_default());
                self.fill_with_tiles(tile, bounds, |g| g.list.push_clip_path(path));
            }
        }
    }

    fn stroke_view(&mut self, path: PathView<'_>, stroke: StrokeRef<'_>) {
        if self.is_clip_empty() || path.verbs().is_empty() {
            return;
        }
        match &self.state.paint {
            Paint::Solid(c) => self.list.stroke_path(path, stroke, *c),
            Paint::Gradient(b) => self.list.stroke_path(path, stroke, &**b),
            Paint::Tiled(_) => {
                let id = AffineTransform::IDENTITY;
                let outline = stroke_to_path(path, stroke, &id, TOLERANCE_FOR_MEASUREMENT);
                self.fill_view(outline.as_view());
            }
        }
    }

    /// Runs `draw` inside a layer if `opacity` is below 1, and not at all if it is 0.
    pub(super) fn with_opacity(&mut self, opacity: f32, draw: impl FnOnce(&mut Self)) {
        if opacity <= 0.0 {
            return;
        }
        let layer = opacity < 1.0;
        if layer {
            self.list.push_layer(opacity, BlendMode::Normal);
        }
        draw(self);
        if layer {
            self.list.pop();
        }
    }
}
