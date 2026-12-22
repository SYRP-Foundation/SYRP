// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! A second renderer for the scenes, on `tiny-skia`: written separately from the crate's lowering,
//! so that a mistake in one shows as a difference. It is never a backend. It handles only what the
//! scenes draw, and panics on anything else.

use syrp_geom::{AffineTransform, Point, Rect};
use syrp_gfx_api::{
    BlendMode, BrushKind, BrushRef, Cap, Colour, DisplayList, FillRule, ImageHandle, Join, Op,
    PathEl, PathView, RenderTarget, ResamplingQuality, StrokeRef,
};
use syrp_render_cpu::GlyphOutlines;
use tiny_skia as ts;

use crate::scenes;

/// Draws `list` over `target`.
pub fn render(list: &DisplayList, target: &mut RenderTarget) {
    let (w, h, scale) = (target.width(), target.height(), target.scale());
    let pixels = target.pixels_mut().unwrap();
    let load = |(handle, side, data)| {
        let size = ts::IntSize::from_wh(side, side).unwrap();
        (handle, ts::Pixmap::from_vec(data, size).unwrap())
    };
    let mut oracle = Oracle {
        images: scenes::images().map(load),
        groups: vec![Group {
            pixels: ts::Pixmap::from_vec(pixels.to_vec(), ts::IntSize::from_wh(w, h).unwrap())
                .unwrap(),
            clips: Vec::new(),
            paint: ts::PixmapPaint::default(),
        }],
        transform: AffineTransform::scale(scale, scale),
        scopes: Vec::new(),
    };
    list.ops().for_each(|op| oracle.op(op));
    while !oracle.scopes.is_empty() {
        oracle.op(Op::Pop);
    }
    pixels.copy_from_slice(oracle.groups[0].pixels.data());
}

/// A layer, or the target itself.
struct Group {
    pixels: ts::Pixmap,
    /// Coverage of the clips opened in this group, each already multiplied with the one before.
    clips: Vec<ts::Mask>,
    /// How the group is put onto the one below.
    paint: ts::PixmapPaint,
}

enum Scope {
    Transform(AffineTransform),
    Clip,
    Layer,
}

struct Oracle {
    images: [(ImageHandle, ts::Pixmap); 2],
    groups: Vec<Group>,
    transform: AffineTransform,
    scopes: Vec<Scope>,
}

impl Oracle {
    fn op(&mut self, op: Op<'_>) {
        match op {
            Op::FillRect { rect, brush, .. } => {
                self.fill(&rect_path(rect), Default::default(), brush)
            }
            Op::FillPath { path, brush, .. } => {
                self.fill(&convert_path(path, Point::new(0.0, 0.0)), rule(path), brush);
            }
            Op::StrokePath {
                path,
                stroke,
                brush,
                ..
            } => {
                let path = convert_path(path, Point::new(0.0, 0.0));
                let (paint, stroke) = (paint(shader(brush)), convert_stroke(stroke));
                self.draw(|to, t, clip| to.stroke_path(&path, &paint, &stroke, t, clip));
            }
            Op::DrawImage {
                image,
                dest,
                placement,
                quality,
                ..
            } => {
                let pixmap = self.image(image);
                let size = Rect::new(0.0, 0.0, pixmap.width() as f32, pixmap.height() as f32);
                let area = placement.apply_to(size, dest).intersection(&dest);
                let fit = convert(&placement.transform_to_fit(size, dest));
                let paint = paint(pattern(&pixmap, quality, fit));
                let path = rect_path(area);
                self.draw(|to, t, clip| to.fill_path(&path, &paint, Default::default(), t, clip));
            }
            Op::DrawGlyphs {
                font,
                size,
                glyphs,
                brush,
                ..
            } => {
                for glyph in glyphs {
                    let outline = scenes::Font.outline(font, glyph.id(), size).unwrap();
                    let path = convert_path(outline.as_view(), glyph.origin());
                    self.fill(&path, rule(outline.as_view()), brush);
                }
            }
            Op::PushClipRect { rect, .. } => self.clip(&rect_path(rect), Default::default()),
            Op::PushClipPath { path, .. } => {
                self.clip(&convert_path(path, Point::new(0.0, 0.0)), rule(path));
            }
            Op::PushClipMask {
                image, transform, ..
            } => {
                let pixmap = self.image(image);
                let mut drawn = self.empty();
                let paint = paint(pattern(
                    &pixmap,
                    ResamplingQuality::Medium,
                    Default::default(),
                ));
                let area = Rect::new(0.0, 0.0, pixmap.width() as f32, pixmap.height() as f32);
                let t = convert(&transform.followed_by(&self.transform));
                drawn.fill_path(&rect_path(area), &paint, Default::default(), t, None);
                let mut mask = ts::Mask::from_pixmap(drawn.as_ref(), ts::MaskType::Alpha);
                if let Some(outer) = self.groups.last().unwrap().clips.last() {
                    let pairs = mask.data_mut().iter_mut().zip(outer.data());
                    pairs.for_each(|(m, o)| *m = (u32::from(*m) * u32::from(*o) / 255) as u8);
                }
                self.push_clip(mask);
            }
            Op::PushTransform { transform, .. } => {
                self.scopes.push(Scope::Transform(self.transform));
                self.transform = transform.followed_by(&self.transform);
            }
            Op::PushLayer { opacity, blend, .. } => {
                let paint = ts::PixmapPaint {
                    opacity,
                    blend_mode: match blend {
                        BlendMode::Normal => ts::BlendMode::SourceOver,
                        BlendMode::Multiply => ts::BlendMode::Multiply,
                        BlendMode::Screen => ts::BlendMode::Screen,
                        other => panic!("no scene uses {other:?}"),
                    },
                    quality: ts::FilterQuality::Nearest,
                };
                let pixels = self.empty();
                let clips = Vec::new();
                self.groups.push(Group {
                    pixels,
                    clips,
                    paint,
                });
                self.scopes.push(Scope::Layer);
            }
            Op::Pop => match self.scopes.pop().unwrap() {
                Scope::Transform(outer) => self.transform = outer,
                Scope::Clip => {
                    self.groups.last_mut().unwrap().clips.pop();
                }
                Scope::Layer => {
                    let layer = self.groups.pop().unwrap();
                    let Group { pixels, clips, .. } = self.groups.last_mut().unwrap();
                    let (from, t) = (layer.pixels.as_ref(), ts::Transform::identity());
                    pixels.draw_pixmap(0, 0, from, &layer.paint, t, clips.last());
                }
            },
            other => panic!("no scene uses {other:?}"),
        }
    }

    fn image(&self, handle: ImageHandle) -> ts::Pixmap {
        let found = self.images.iter().find(|(h, _)| *h == handle);
        found.unwrap().1.clone()
    }

    fn empty(&self) -> ts::Pixmap {
        let target = &self.groups[0].pixels;
        ts::Pixmap::new(target.width(), target.height()).unwrap()
    }

    fn draw(&mut self, f: impl FnOnce(&mut ts::Pixmap, ts::Transform, Option<&ts::Mask>)) {
        let Group { pixels, clips, .. } = self.groups.last_mut().unwrap();
        f(pixels, convert(&self.transform), clips.last());
    }

    fn fill(&mut self, path: &ts::Path, rule: ts::FillRule, brush: BrushRef<'_>) {
        let paint = paint(shader(brush));
        self.draw(|to, t, clip| to.fill_path(path, &paint, rule, t, clip));
    }

    fn clip(&mut self, path: &ts::Path, rule: ts::FillRule) {
        let t = convert(&self.transform);
        let mask = match self.groups.last().unwrap().clips.last() {
            Some(outer) => {
                let mut mask = outer.clone();
                mask.intersect_path(path, rule, true, t);
                mask
            }
            None => {
                let empty = self.empty();
                let mut mask = ts::Mask::new(empty.width(), empty.height()).unwrap();
                mask.fill_path(path, rule, true, t);
                mask
            }
        };
        self.push_clip(mask);
    }

    fn push_clip(&mut self, mask: ts::Mask) {
        self.groups.last_mut().unwrap().clips.push(mask);
        self.scopes.push(Scope::Clip);
    }
}

fn convert(t: &AffineTransform) -> ts::Transform {
    let [a, b, c, d, e, f] = [t.m00, t.m10, t.m01, t.m11, t.m02, t.m12].map(|v| v as f32);
    ts::Transform::from_row(a, b, c, d, e, f)
}

fn colour(c: Colour) -> ts::Color {
    let [r, g, b, a] = c.to_rgba();
    ts::Color::from_rgba8(r, g, b, a)
}

fn rule(path: PathView<'_>) -> ts::FillRule {
    match path.fill_rule() {
        FillRule::EvenOdd => ts::FillRule::EvenOdd,
        _ => ts::FillRule::Winding,
    }
}

fn rect_path(r: Rect<f32>) -> ts::Path {
    ts::PathBuilder::from_rect(ts::Rect::from_xywh(r.x(), r.y(), r.width(), r.height()).unwrap())
}

/// The path moved by `by`.
fn convert_path(path: PathView<'_>, by: Point<f32>) -> ts::Path {
    let mut to = ts::PathBuilder::new();
    let at = |p: Point<f32>| (p.x + by.x, p.y + by.y);
    for element in path.elements() {
        match element {
            PathEl::MoveTo(p) => to.move_to(at(p).0, at(p).1),
            PathEl::LineTo(p) => to.line_to(at(p).0, at(p).1),
            PathEl::QuadTo(c, p) => to.quad_to(at(c).0, at(c).1, at(p).0, at(p).1),
            PathEl::CubicTo(c, d, p) => {
                to.cubic_to(at(c).0, at(c).1, at(d).0, at(d).1, at(p).0, at(p).1);
            }
            _ => to.close(),
        }
    }
    to.finish().unwrap()
}

fn convert_stroke(s: StrokeRef<'_>) -> ts::Stroke {
    ts::Stroke {
        width: s.width(),
        miter_limit: s.miter_limit(),
        line_cap: match s.cap() {
            Cap::Round => ts::LineCap::Round,
            Cap::Square => ts::LineCap::Square,
            _ => ts::LineCap::Butt,
        },
        line_join: match s.join() {
            Join::Round => ts::LineJoin::Round,
            Join::Bevel => ts::LineJoin::Bevel,
            _ => ts::LineJoin::Miter,
        },
        dash: ts::StrokeDash::new(s.dashes().to_vec(), s.dash_offset()),
    }
}

fn paint(shader: ts::Shader<'_>) -> ts::Paint<'_> {
    ts::Paint {
        shader,
        ..Default::default()
    }
}

fn pattern(p: &ts::Pixmap, quality: ResamplingQuality, fit: ts::Transform) -> ts::Shader<'_> {
    let quality = match quality {
        ResamplingQuality::Low => ts::FilterQuality::Nearest,
        ResamplingQuality::Medium => ts::FilterQuality::Bilinear,
        ResamplingQuality::High => ts::FilterQuality::Bicubic,
    };
    ts::Pattern::new(p.as_ref(), ts::SpreadMode::Pad, quality, 1.0, fit)
}

fn shader(brush: BrushRef<'_>) -> ts::Shader<'static> {
    let stop =
        |s: &syrp_gfx_api::GradientStop| ts::GradientStop::new(s.offset(), colour(s.colour()));
    let stops: Vec<_> = brush.stops().iter().map(stop).collect();
    let at = |p: Point<f32>| ts::Point::from_xy(p.x, p.y);
    let (pad, id) = (ts::SpreadMode::Pad, ts::Transform::identity());
    let gradient = match brush.kind() {
        BrushKind::Solid(c) => Some(ts::Shader::SolidColor(colour(c))),
        BrushKind::Linear { start, end, .. } => {
            ts::LinearGradient::new(at(start), at(end), stops, pad, id)
        }
        BrushKind::Radial { centre, radius, .. } => {
            ts::RadialGradient::new(at(centre), 0.0, at(centre), radius, stops, pad, id)
        }
        BrushKind::TwoPointConical {
            start,
            start_radius,
            end,
            end_radius,
            ..
        } => ts::RadialGradient::new(at(start), start_radius, at(end), end_radius, stops, pad, id),
        other => panic!("no scene uses {other:?}"),
    };
    gradient.unwrap()
}
