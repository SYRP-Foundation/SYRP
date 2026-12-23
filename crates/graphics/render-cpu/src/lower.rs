// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Walks the ops of a display list once and turns them into `vello_cpu` calls.
//!
//! Geometry a display list can hold but no pixel can show is dealt with here, so the backend
//! only sees numbers it handles: a shape or transform that is not finite, or a transform that
//! flattens everything, draws nothing and clips everything away.

use std::sync::Arc;

use syrp_geom::{AffineTransform, Point, Rect};
use syrp_gfx_api::{
    BlendMode, BrushRef, FontHandle, Glyph, ImageHandle, Op, PathEl, PathView, RenderError,
    ResamplingQuality, StrokeRef,
};
use vello_cpu::kurbo::{self, Affine, BezPath};
use vello_cpu::peniko::{self, ImageSampler};
use vello_cpu::{Image, ImageSource, Mask, Pixmap, RenderContext, RenderSettings, Resources};

use crate::choices::{Choices, ClipEdges};
use crate::convert;
use crate::glyphs::GlyphCache;
use crate::images::ImageStore;

/// Strokes are drawn at least this many physical pixels wide, so a hairline keeps about a
/// quarter of its colour instead of fading out as the width goes to 0.
const MIN_STROKE_PIXELS: f64 = 0.25;
/// How far, in pixels, a whole-pixel clip may reach into a pixel without counting as touching it.
/// It absorbs rounding errors of the transform, so that an edge meant for a boundary adds no row.
const CLIP_SLACK: f64 = 1.0e-3;

/// A dashed stroke that would need more dashes than this is drawn solid. A dash counts as many
/// times as the square root of its width in pixels, since that is how round caps get costly.
/// The backend also counts overlapping edges left of the target in an `i16`.
const MAX_DASHES: f64 = 30_000.0;

/// Curves with an end or control point further out than this (in physical pixels) are drawn as
/// straight lines: the number of segments a curve needs grows with its size, without limit.
const MAX_CURVE_PIXELS: f64 = 1.0e6;

/// Strokes are drawn at most this wide, for the same reason: round caps and joins are curves.
const MAX_STROKE_PIXELS: f64 = 1.0e6;

/// How far the lines of a curve may be from it, in physical pixels: what the backend uses.
const TOLERANCE: f64 = 0.25;

/// Paths with more elements than this are cut off at the left edge of the target before the backend
/// sees them. It adds up the edges beyond that edge in an `i16` per row of tiles, and an element
/// makes a few edges at most, also when it is stroked.
const MAX_UNCUT_ELEMENTS: usize = 4_000;

/// What the image masks of one render may cost. The backend keeps every mask that something was
/// drawn under until the render ends, so closed masks count as much as open ones.
struct MaskBudget {
    /// The pixels of all masks, each as large as the target: a byte of memory each.
    held: u64,
    /// The pixels that the mask images cover: the time to draw them.
    drawn: u64,
}

impl MaskBudget {
    /// So many masks fit however large the target is: together four times its own memory.
    const MIN_MASKS: u64 = 16;

    /// 512 MiB, and a few seconds, or more for a target so large that it needs more itself.
    fn new(target_pixels: u64) -> Self {
        let least = target_pixels * Self::MIN_MASKS;
        Self {
            held: least.max(1 << 29),
            drawn: least.max(1 << 27),
        }
    }

    /// Takes a mask out of the budget; false, and nothing taken, if it does not fit.
    fn take(&mut self, held: u64, drawn: u64) -> bool {
        let left = self
            .held
            .checked_sub(held)
            .zip(self.drawn.checked_sub(drawn));
        (self.held, self.drawn) = left.unwrap_or((self.held, self.drawn));
        left.is_some()
    }
}

/// What the innermost open `Push*` op has to undo when it is popped.
enum Scope {
    Transform(AffineTransform),
    Clip,
    /// The mask that was in force outside.
    Mask(Option<Mask>),
    /// The mask that was in force outside, which applies to the layer as a whole.
    Layer(Option<Mask>),
}

/// Plays ops into a [`RenderContext`].
pub(crate) struct Lowering<'a> {
    ctx: &'a mut RenderContext,
    /// Reused for every path.
    path: BezPath,
    /// User units to physical pixels.
    transform: AffineTransform,
    scopes: Vec<Scope>,
    ops: usize,
    skipped: usize,
    choices: Choices,
    images: &'a ImageStore,
    glyphs: &'a mut GlyphCache,
    /// The product of the open image masks, in physical pixels.
    mask: Option<Mask>,
    mask_budget: MaskBudget,
    /// Draws masks; made for the first one.
    mask_ctx: Option<RenderContext>,
}

/// How far the transform stretches the unit vector it stretches most.
fn stretch(t: &AffineTransform) -> f64 {
    0.5 * ((t.m00 + t.m11).hypot(t.m10 - t.m01) + (t.m00 - t.m11).hypot(t.m10 + t.m01))
}

/// Whether the transform is finite and maps an area onto an area.
fn usable(t: &AffineTransform) -> bool {
    let det = t.determinant();
    convert::affine(t).is_finite() && det.is_finite() && det != 0.0
}

/// Whether the transform only moves by whole pixels.
fn is_whole_translation(t: &AffineTransform) -> bool {
    let [a, b, c, d, e, f] = convert::affine(t).as_coeffs();
    [a, b, c, d] == [1.0, 0.0, 0.0, 1.0] && e.fract() == 0.0 && f.fract() == 0.0
}

/// A paint showing `pixmap` with its corner at the origin; `None` if it has no pixels.
fn image_paint(pixmap: &Arc<Pixmap>, quality: ResamplingQuality) -> Option<Image> {
    (pixmap.width() > 0 && pixmap.height() > 0).then(|| Image {
        image: ImageSource::Pixmap(Arc::clone(pixmap)),
        sampler: ImageSampler::new().with_quality(convert::quality(quality)),
    })
}

impl<'a> Lowering<'a> {
    /// Starts with `root` as the outermost transform.
    pub(crate) fn new(
        ctx: &'a mut RenderContext,
        root: AffineTransform,
        choices: Choices,
        images: &'a ImageStore,
        glyphs: &'a mut GlyphCache,
    ) -> Self {
        let pixels = u64::from(ctx.width()) * u64::from(ctx.height());
        let mask_budget = MaskBudget::new(pixels);
        Self {
            ctx,
            path: BezPath::new(),
            transform: root,
            scopes: Vec::new(),
            ops: 0,
            skipped: 0,
            choices,
            images,
            glyphs,
            mask: None,
            mask_budget,
            mask_ctx: None,
        }
    }

    /// Plays every op, then closes the scopes that are still open. Returns how many ops there
    /// were and how many of them this crate does not know.
    pub(crate) fn play<'l>(
        mut self,
        ops: impl Iterator<Item = Op<'l>>,
    ) -> Result<(usize, usize), RenderError> {
        for op in ops {
            self.ops += 1;
            self.op(op)?;
        }
        while !self.scopes.is_empty() {
            self.pop();
        }
        Ok((self.ops, self.skipped))
    }

    fn op(&mut self, op: Op<'_>) -> Result<(), RenderError> {
        match op {
            Op::FillRect { rect, brush, .. } => {
                let rect = convert::rect(rect);
                if rect.is_finite() && self.set_brush(brush, 1.0) {
                    self.ctx.fill_rect(&rect);
                }
            }
            Op::FillPath { path, brush, .. } => {
                if self.load(path, 1.0) && self.set_brush(brush, 1.0) {
                    self.fill_loaded(1.0);
                }
            }
            Op::StrokePath {
                path,
                stroke,
                brush,
                ..
            } => self.stroke(path, stroke, brush),
            Op::DrawImage {
                image,
                dest,
                placement,
                quality,
                ..
            } => {
                let pixmap = self.image(image)?;
                let size = Rect::new(0.0, 0.0, pixmap.width().into(), pixmap.height().into());
                let fit = placement.transform_to_fit(size, dest);
                let area = placement.apply_to(size, dest).intersection(&dest);
                self.draw_image(&pixmap, &fit, area, quality);
            }
            Op::DrawGlyphs {
                font,
                size,
                glyphs,
                brush,
                ..
            } => self.draw_glyphs(font, size, glyphs, brush)?,
            Op::PushClipMask {
                image, transform, ..
            } => {
                let pixmap = self.image(image)?;
                self.push_mask(&pixmap, &transform);
            }
            Op::PushClipRect { rect, .. } => {
                let rect = convert::rect(rect);
                if rect.is_finite() && self.visible() {
                    self.ctx.set_transform(convert::affine(&self.transform));
                    let rect = self.settle_clip(rect);
                    self.ctx.push_clip_rect(&rect);
                } else {
                    self.clip_everything();
                }
                self.scopes.push(Scope::Clip);
            }
            Op::PushClipPath { path, .. } => {
                if self.load(path, 1.0) && self.visible() {
                    self.ctx.set_transform(convert::affine(&self.transform));
                    self.cut_loaded(1.0);
                    self.ctx.push_clip_path(&self.path);
                } else {
                    self.clip_everything();
                }
                self.scopes.push(Scope::Clip);
            }
            Op::PushTransform { transform, .. } => {
                self.scopes.push(Scope::Transform(self.transform));
                self.transform = transform.followed_by(&self.transform);
            }
            Op::PushLayer { opacity, blend, .. } => self.push_layer(opacity, blend),
            Op::Pop => self.pop(),
            _ => self.skip(),
        }
        Ok(())
    }

    /// Counts an op added to the contract after this crate was written.
    fn skip(&mut self) {
        self.skipped += 1;
    }

    fn push_layer(&mut self, opacity: f32, blend: BlendMode) {
        let blend = peniko::BlendMode::from(convert::mix(blend));
        self.ctx
            .push_layer(None, Some(blend), Some(opacity), self.mask.clone(), None);
        // The layer is masked once, as a whole, so its content is drawn without the mask.
        let outer = self.mask.take();
        self.apply_mask();
        self.scopes.push(Scope::Layer(outer));
    }

    /// Closes the innermost scope; does nothing when none is open.
    fn pop(&mut self) {
        match self.scopes.pop() {
            Some(Scope::Transform(outer)) => self.transform = outer,
            Some(Scope::Clip) => self.ctx.pop_clip(),
            Some(Scope::Mask(outer)) => {
                self.mask = outer;
                self.apply_mask();
            }
            Some(Scope::Layer(outer)) => {
                self.ctx.pop_layer();
                self.mask = outer;
                self.apply_mask();
            }
            None => {}
        }
    }

    /// The clip rectangle to use for `rect`, in the space the context's transform is then in.
    fn settle_clip(&mut self, rect: kurbo::Rect) -> kurbo::Rect {
        let user = convert::affine(&self.transform);
        let [_, b, c, ..] = user.as_coeffs();
        let upright = (b, c) == (0.0, 0.0);
        if self.choices.clip_edges == ClipEdges::Smooth || !upright {
            return rect;
        }
        self.ctx.set_transform(Affine::IDENTITY);
        let r = user.transform_rect_bbox(rect);
        if r.is_zero_area() {
            return r;
        }
        let first = |edge: f64| (edge + CLIP_SLACK).floor();
        let end = |edge: f64| (edge - CLIP_SLACK).ceil();
        kurbo::Rect::new(first(r.x0), first(r.y0), end(r.x1), end(r.y1))
    }

    fn image(&self, handle: ImageHandle) -> Result<Arc<Pixmap>, RenderError> {
        let found = self.images.get(handle).cloned();
        found.ok_or(RenderError::UnknownImage(handle))
    }

    /// Paints `area` (user units) with `pixmap`, whose pixels `fit` maps to user units.
    fn draw_image(
        &mut self,
        pixmap: &Arc<Pixmap>,
        fit: &AffineTransform,
        area: Rect<f32>,
        quality: ResamplingQuality,
    ) {
        let area = convert::rect(area);
        // The backend's cubic filter softens even an unscaled image; pixels that land exactly on
        // pixels are copied instead.
        let quality = match is_whole_translation(&fit.followed_by(&self.transform)) {
            true => ResamplingQuality::Low,
            false => quality,
        };
        let paint = image_paint(pixmap, quality);
        if let Some(paint) = paint.filter(|_| area.is_finite() && self.visible() && usable(fit)) {
            self.ctx.set_transform(convert::affine(&self.transform));
            self.ctx.set_paint_transform(convert::affine(fit));
            self.ctx.set_paint(paint);
            self.ctx.fill_rect(&area);
        }
    }

    fn draw_glyphs(
        &mut self,
        font: FontHandle,
        size: f32,
        glyphs: &[Glyph],
        brush: BrushRef<'_>,
    ) -> Result<(), RenderError> {
        let drawable = size > 0.0 && size.is_finite();
        if !drawable {
            return Ok(());
        }
        // Resolved before looking at the brush, so an unknown font always fails.
        let visible = self.set_brush(brush, 1.0);
        for glyph in glyphs {
            let outline = self.glyphs.get(font, glyph.id(), size);
            let outline = outline.ok_or(RenderError::UnknownFont(font))?;
            if visible && self.load_at(outline.as_view(), 1.0, glyph.origin()) {
                self.fill_loaded(1.0);
            }
        }
        Ok(())
    }

    /// Opens a scope in which everything drawn is multiplied by the alpha of `pixmap`, placed by
    /// `transform`. Outside the image nothing shows.
    fn push_mask(&mut self, pixmap: &Arc<Pixmap>, transform: &AffineTransform) {
        let placed = transform.followed_by(&self.transform);
        let paint = image_paint(pixmap, ResamplingQuality::Medium).filter(|_| usable(&placed));
        let (w, h) = (self.ctx.width(), self.ctx.height());
        // The part of the target that the image reaches. Only that part is drawn.
        let (iw, ih) = (f64::from(pixmap.width()), f64::from(pixmap.height()));
        let image = kurbo::Rect::new(0.0, 0.0, iw, ih);
        let placed = convert::affine(&placed);
        let area = placed.transform_rect_bbox(image).expand();
        let (x0, x1) = (area.x0.max(0.0) as u16, area.x1.min(w.into()) as u16);
        let (y0, y1) = (area.y0.max(0.0) as u16, area.y1.min(h.into()) as u16);
        let pixels = |w: u16, h: u16| u64::from(w) * u64::from(h);
        let fits = |budget: &mut MaskBudget| budget.take(pixels(w, h), pixels(x1 - x0, y1 - y0));
        let shows = paint.is_some() && x0 < x1 && y0 < y1;
        let (Some(paint), true) = (paint, shows && fits(&mut self.mask_budget)) else {
            self.clip_everything();
            self.scopes.push(Scope::Clip);
            return;
        };

        let (aw, ah) = (x1 - x0, y1 - y0);
        let ctx = self.mask_ctx.get_or_insert_with(|| {
            let settings = RenderSettings {
                num_threads: 0,
                ..*self.ctx.render_settings()
            };
            RenderContext::new_with(aw, ah, settings)
        });
        ctx.reset_and_resize(aw, ah);
        ctx.set_transform(placed.then_translate((-f64::from(x0), -f64::from(y0)).into()));
        ctx.set_paint(paint);
        ctx.fill_rect(&image);
        let mut drawn = Pixmap::new(aw, ah);
        ctx.render(&mut drawn, &mut Resources::new());

        let mut alpha = vec![0; usize::from(w) * usize::from(h)];
        let rows = alpha.chunks_exact_mut(w.into()).zip(0..).skip(y0.into());
        for ((row, y), drawn) in rows.zip(drawn.data().chunks_exact(aw.into())) {
            let row = row[x0.into()..x1.into()].iter_mut().zip(x0..);
            for ((a, x), drawn) in row.zip(drawn) {
                let outer = self.mask.as_ref().map_or(255, |m| m.sample(x, y));
                *a = ((u16::from(drawn.a) * u16::from(outer) + 127) / 255) as u8;
            }
        }
        let outer = self.mask.replace(Mask::from_parts(alpha, w, h));
        self.scopes.push(Scope::Mask(outer));
        self.apply_mask();
    }

    /// Makes the backend use the current mask for what is drawn next.
    fn apply_mask(&mut self) {
        match &self.mask {
            Some(mask) => self.ctx.set_mask(mask.clone()),
            None => self.ctx.reset_mask(),
        }
    }

    fn clip_everything(&mut self) {
        self.ctx.reset_transform();
        self.ctx.push_clip_rect(&kurbo::Rect::ZERO);
    }

    /// Whether the transform maps an area onto an area.
    fn visible(&self) -> bool {
        usable(&self.transform)
    }

    /// Sets the transform and the paint for a shape whose coordinates are user units times
    /// `scale`. False if nothing would show.
    fn set_brush(&mut self, brush: BrushRef<'_>, scale: f64) -> bool {
        if !self.visible() {
            return false;
        }
        let Some(paint) = convert::paint(brush, self.choices.gradient_space) else {
            return false;
        };
        let user = convert::affine(&self.transform);
        self.ctx.set_transform(user * Affine::scale(1.0 / scale));
        self.ctx.set_paint_transform(Affine::scale(scale));
        self.ctx.set_paint(paint);
        true
    }

    fn load(&mut self, path: PathView<'_>, scale: f64) -> bool {
        self.load_at(path, scale, Point::new(0.0, 0.0))
    }

    /// Loads `path`, moved by `origin` and multiplied by `scale`, into the scratch path and sets its fill rule. False
    /// if the path is empty or not finite.
    fn load_at(&mut self, path: PathView<'_>, scale: f64, origin: Point<f32>) -> bool {
        self.path.truncate(0);
        let finite = |p: &Point<f32>| p.x.is_finite() && p.y.is_finite();
        if !path.points().iter().all(finite) || !finite(&origin) {
            return false;
        }
        let origin = convert::point(origin).to_vec2();
        let map = |p| ((convert::point(p).to_vec2() + origin) * scale).to_point();
        let limit = MAX_CURVE_PIXELS * scale / stretch(&self.transform);
        // Whether each subpath's start and the current point are out of reach. A curve is a line
        // if any of its points is, the one it starts from included.
        let far = |p: kurbo::Point| p.x.abs() > limit || p.y.abs() > limit;
        let (mut start, mut last) = (false, false);
        for el in path.elements() {
            let el = match el {
                PathEl::MoveTo(p) => {
                    start = far(map(p));
                    kurbo::PathEl::MoveTo(map(p))
                }
                PathEl::LineTo(p) => kurbo::PathEl::LineTo(map(p)),
                PathEl::QuadTo(c, p) => {
                    let (c, p) = (map(c), map(p));
                    if last || far(c) || far(p) {
                        kurbo::PathEl::LineTo(p)
                    } else {
                        kurbo::PathEl::QuadTo(c, p)
                    }
                }
                PathEl::CubicTo(a, b, p) => {
                    let (a, b, p) = (map(a), map(b), map(p));
                    if last || far(a) || far(b) || far(p) {
                        kurbo::PathEl::LineTo(p)
                    } else {
                        kurbo::PathEl::CurveTo(a, b, p)
                    }
                }
                _ => kurbo::PathEl::ClosePath,
            };
            last = el.end_point().map_or(start, far);
            self.path.push(el);
        }
        self.ctx.set_fill_rule(convert::fill_rule(path.fill_rule()));
        !self.path.elements().is_empty()
    }

    /// Strokes `path` in a space where one unit is about one physical pixel. The backend picks
    /// its curve tolerance from two of the transform's four coefficients, which is wrong under
    /// rotation; without a scale left in the transform it has nothing to get wrong.
    fn stroke(&mut self, path: PathView<'_>, stroke: StrokeRef<'_>, brush: BrushRef<'_>) {
        let scale = stretch(&self.transform);
        let width = f64::from(stroke.width()) * scale;
        // `width > 0` is also false for NaN, which an unusable transform gives.
        if !(width > 0.0 && width.is_finite()) || !self.visible() || !self.load(path, scale) {
            return;
        }
        let width = width.clamp(MIN_STROKE_PIXELS, MAX_STROKE_PIXELS);
        let mut style = kurbo::Stroke::new(width)
            .with_join(convert::join(stroke.join()))
            .with_caps(convert::cap(stroke.cap()))
            .with_miter_limit(f64::from(stroke.miter_limit()));
        let dashes = stroke.dashes().iter().map(|&d| f64::from(d) * scale);
        let period: f64 = dashes.clone().sum();
        let wanted = self.path.control_length() / period * dashes.len() as f64;
        if period > 0.0 && period.is_finite() && wanted * width.max(1.0).sqrt() <= MAX_DASHES {
            style = style.with_dashes(f64::from(stroke.dash_offset()) * scale, dashes);
        }
        if self.set_brush(brush, scale) {
            if self.path.elements().len() > MAX_UNCUT_ELEMENTS {
                let options = kurbo::StrokeOpts::default();
                self.path = kurbo::stroke(self.path.iter(), &style, &options, TOLERANCE);
                self.ctx.set_fill_rule(peniko::Fill::NonZero);
                self.fill_loaded(scale);
            } else {
                self.ctx.set_stroke(style);
                self.ctx.stroke_path(&self.path);
            }
        }
    }

    /// Fills the scratch path, which was loaded with `scale`, with the brush that is set.
    fn fill_loaded(&mut self, scale: f64) {
        let user = *self.ctx.transform();
        let cut = self.cut_loaded(scale);
        self.ctx.fill_path(&self.path);
        if cut {
            // The next glyph of a run relies on the transforms that the brush was set with.
            self.ctx.set_transform(user);
            self.ctx.set_paint_transform(Affine::scale(scale));
        }
    }

    /// Cuts a very long scratch path at the left edge of the target, and turns it into lines in
    /// physical pixels. Whether it did.
    fn cut_loaded(&mut self, scale: f64) -> bool {
        let long = self.path.elements().len() > MAX_UNCUT_ELEMENTS;
        if long {
            let user = convert::affine(&self.transform);
            self.path.apply_affine(user * Affine::scale(1.0 / scale));
            self.path = cut_at_zero(&self.path);
            self.ctx.set_transform(Affine::IDENTITY);
            self.ctx.set_paint_transform(user);
        }
        long
    }
}

/// Flattens `path` and moves everything left of x = 0 onto that line, which changes nothing to
/// the right of it: an edge still passes the same rows, in the same direction.
fn cut_at_zero(path: &BezPath) -> BezPath {
    let mut out = BezPath::new();
    let (mut start, mut last) = (kurbo::Point::ZERO, kurbo::Point::ZERO);
    let line = |out: &mut BezPath, from: kurbo::Point, to: kurbo::Point| {
        if (from.x < 0.0) != (to.x < 0.0) {
            let y = from.y + (to.y - from.y) * (from.x / (from.x - to.x));
            out.line_to((0.0, y));
        }
        out.line_to((to.x.max(0.0), to.y));
    };
    kurbo::flatten(path, TOLERANCE, |el| match el {
        kurbo::PathEl::MoveTo(p) => {
            // A fill closes open subpaths, and that edge has to be cut as well.
            if !out.elements().is_empty() {
                line(&mut out, last, start);
            }
            (start, last) = (p, p);
            out.move_to((p.x.max(0.0), p.y));
        }
        kurbo::PathEl::LineTo(p) => {
            line(&mut out, last, p);
            last = p;
        }
        _ => {
            line(&mut out, last, start);
            last = start;
        }
    });
    line(&mut out, last, start);
    out
}

/// The length of a path's control polygon, which is never less than the path's own.
trait ControlLength {
    fn control_length(&self) -> f64;
}

impl ControlLength for BezPath {
    fn control_length(&self) -> f64 {
        let (mut start, mut last, mut total) = (kurbo::Point::ZERO, kurbo::Point::ZERO, 0.0);
        let mut line = |to: kurbo::Point, last: &mut kurbo::Point| {
            total += (to - *last).hypot();
            *last = to;
        };
        for el in self.elements() {
            match *el {
                kurbo::PathEl::MoveTo(p) => (start, last) = (p, p),
                kurbo::PathEl::LineTo(p) => line(p, &mut last),
                kurbo::PathEl::QuadTo(a, p) => [a, p].iter().for_each(|&p| line(p, &mut last)),
                kurbo::PathEl::CurveTo(a, b, p) => {
                    [a, b, p].iter().for_each(|&p| line(p, &mut last));
                }
                kurbo::PathEl::ClosePath => line(start, &mut last),
            }
        }
        total
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use syrp_gfx_api::{Colour, DisplayList};
    use vello_cpu::Level;

    fn context() -> RenderContext {
        let settings = RenderSettings {
            level: Level::baseline(),
            num_threads: 0,
        };
        RenderContext::new_with(8, 8, settings)
    }

    /// `DisplayList::pop` never records one, so this goes below the list.
    #[test]
    fn b2_an_unmatched_pop_is_ignored_syrp_choice() {
        let mut list = DisplayList::new();
        list.push_clip_rect(Rect::new(0, 0, 4, 4));
        list.fill_rect(Rect::new(0, 0, 8, 8), Colour::BLACK);
        let mut ctx = context();
        let (images, mut glyphs) = (ImageStore::new(), GlyphCache::new(None, 1));
        let pops = [Op::Pop, Op::Pop];
        let ops = pops.into_iter().chain(list.ops()).chain(pops);
        let played = Lowering::new(
            &mut ctx,
            AffineTransform::IDENTITY,
            Choices::default(),
            &images,
            &mut glyphs,
        )
        .play(ops);
        assert_eq!(played, Ok((6, 0)));
    }

    /// No op is unknown yet, so this calls what the walk does with one.
    #[test]
    fn b2_an_unknown_op_is_counted_and_left_out() {
        let mut ctx = context();
        let (images, mut glyphs) = (ImageStore::new(), GlyphCache::new(None, 1));
        let mut lowering = Lowering::new(
            &mut ctx,
            AffineTransform::IDENTITY,
            Choices::default(),
            &images,
            &mut glyphs,
        );
        lowering.skip();
        assert_eq!(lowering.play([Op::Pop].into_iter()), Ok((1, 1)));
    }

    #[test]
    fn b2_stretch_is_the_largest_singular_value() {
        let turned = AffineTransform::rotation(0.7).followed_by(&AffineTransform::scale(3.0, 0.5));
        for (t, want) in [
            (AffineTransform::scale(-2.0, 5.0), 5.0),
            (AffineTransform::rotation(1.0), 1.0),
            (turned, 3.0),
            (AffineTransform::scale(0.0, 0.0), 0.0),
        ] {
            assert!((stretch(&t) - want).abs() < 1.0e-9, "{t:?}");
        }
    }

    #[test]
    fn b3_the_mask_budget_limits_memory_and_drawing() {
        let full_hd = 1920 * 1080;
        let count =
            |mut b: MaskBudget, held, drawn| (0..999).take_while(|_| b.take(held, drawn)).count();
        // Small masks run out of memory first, large ones out of time.
        assert_eq!(count(MaskBudget::new(full_hd), full_hd, 100), 258);
        assert_eq!(count(MaskBudget::new(full_hd), full_hd, full_hd), 64);
        // The largest target there can be still gets some.
        let largest = 65_408 * 65_408;
        assert_eq!(count(MaskBudget::new(largest), largest, largest), 16);
    }
}
