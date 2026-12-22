// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Walks the ops of a display list once and turns them into `vello_cpu` calls.
//!
//! Geometry a display list can hold but no pixel can show is dealt with here, so the backend
//! only sees numbers it handles: a shape or transform that is not finite, or a transform that
//! flattens everything, draws nothing and clips everything away.

use syrp_geom::AffineTransform;
use syrp_gfx_api::{BlendMode, BrushRef, Op, PathEl, PathView, RenderError, StrokeRef};
use vello_cpu::kurbo::{self, Affine, BezPath};
use vello_cpu::{RenderContext, peniko};

use crate::convert;

/// Strokes are drawn at least this many physical pixels wide, so a hairline keeps about a
/// quarter of its colour instead of fading out as the width goes to 0.
const MIN_STROKE_PIXELS: f64 = 0.25;

/// A dashed stroke that would need more dashes than this is drawn solid. A dash counts as many
/// times as the square root of its width in pixels, since that is how round caps get costly.
const MAX_DASHES: f64 = 200_000.0;

/// Curves with an end or control point further out than this (in physical pixels) are drawn as
/// straight lines: the number of segments a curve needs grows with its size, without limit.
const MAX_CURVE_PIXELS: f64 = 1.0e6;

/// Strokes are drawn at most this wide, for the same reason: round caps and joins are curves.
const MAX_STROKE_PIXELS: f64 = 1.0e6;

/// What the innermost open `Push*` op has to undo when it is popped.
enum Scope {
    Transform(AffineTransform),
    Clip,
    Layer,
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
}

/// How far the transform stretches the unit vector it stretches most.
fn stretch(t: &AffineTransform) -> f64 {
    0.5 * ((t.m00 + t.m11).hypot(t.m10 - t.m01) + (t.m00 - t.m11).hypot(t.m10 + t.m01))
}

impl<'a> Lowering<'a> {
    /// Starts with `root` as the outermost transform.
    pub(crate) fn new(ctx: &'a mut RenderContext, root: AffineTransform) -> Self {
        Self {
            ctx,
            path: BezPath::new(),
            transform: root,
            scopes: Vec::new(),
            ops: 0,
            skipped: 0,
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
                    self.ctx.fill_path(&self.path);
                }
            }
            Op::StrokePath {
                path,
                stroke,
                brush,
                ..
            } => self.stroke(path, stroke, brush),
            // The image and font stores arrive with B3 and B4; until then no handle resolves.
            Op::DrawImage { image, .. } | Op::PushClipMask { image, .. } => {
                return Err(RenderError::UnknownImage(image));
            }
            Op::DrawGlyphs { font, .. } => return Err(RenderError::UnknownFont(font)),
            Op::PushClipRect { rect, .. } => {
                let rect = convert::rect(rect);
                if rect.is_finite() && self.visible() {
                    self.ctx.set_transform(convert::affine(&self.transform));
                    self.ctx.push_clip_rect(&rect);
                } else {
                    self.clip_everything();
                }
                self.scopes.push(Scope::Clip);
            }
            Op::PushClipPath { path, .. } => {
                if self.load(path, 1.0) && self.visible() {
                    self.ctx.set_transform(convert::affine(&self.transform));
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
            .push_layer(None, Some(blend), Some(opacity), None, None);
        self.scopes.push(Scope::Layer);
    }

    /// Closes the innermost scope; does nothing when none is open.
    fn pop(&mut self) {
        match self.scopes.pop() {
            Some(Scope::Transform(outer)) => self.transform = outer,
            Some(Scope::Clip) => self.ctx.pop_clip(),
            Some(Scope::Layer) => self.ctx.pop_layer(),
            None => {}
        }
    }

    fn clip_everything(&mut self) {
        self.ctx.reset_transform();
        self.ctx.push_clip_rect(&kurbo::Rect::ZERO);
    }

    /// Whether the transform maps an area onto an area.
    fn visible(&self) -> bool {
        let det = self.transform.determinant();
        convert::affine(&self.transform).is_finite() && det.is_finite() && det != 0.0
    }

    /// Sets the transform and the paint for a shape whose coordinates are user units times
    /// `scale`. False if nothing would show.
    fn set_brush(&mut self, brush: BrushRef<'_>, scale: f64) -> bool {
        if !self.visible() {
            return false;
        }
        let Some(paint) = convert::paint(brush) else {
            return false;
        };
        let user = convert::affine(&self.transform);
        self.ctx.set_transform(user * Affine::scale(1.0 / scale));
        self.ctx.set_paint_transform(Affine::scale(scale));
        self.ctx.set_paint(paint);
        true
    }

    /// Loads `path`, multiplied by `scale`, into the scratch path and sets its fill rule. False
    /// if the path is empty or not finite.
    fn load(&mut self, path: PathView<'_>, scale: f64) -> bool {
        self.path.truncate(0);
        if !path
            .points()
            .iter()
            .all(|p| p.x.is_finite() && p.y.is_finite())
        {
            return false;
        }
        let map = |p| (convert::point(p).to_vec2() * scale).to_point();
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
            self.ctx.set_stroke(style);
            self.ctx.stroke_path(&self.path);
        }
    }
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
    use syrp_geom::Rect;
    use syrp_gfx_api::{Colour, DisplayList};
    use vello_cpu::{Level, RenderSettings};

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
        let pops = [Op::Pop, Op::Pop];
        let ops = pops.into_iter().chain(list.ops()).chain(pops);
        let played = Lowering::new(&mut ctx, AffineTransform::IDENTITY).play(ops);
        assert_eq!(played, Ok((6, 0)));
    }

    /// No op is unknown yet, so this calls what the walk does with one.
    #[test]
    fn b2_an_unknown_op_is_counted_and_left_out() {
        let mut ctx = context();
        let mut lowering = Lowering::new(&mut ctx, AffineTransform::IDENTITY);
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
}
