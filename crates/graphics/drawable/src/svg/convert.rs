// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! From `usvg`'s tree to drawables.

use syrp_geom::{AffineTransform, Rect};
use syrp_gfx::{FillType, PathQuery, colours};
use syrp_gfx_api::{Cap, FillRule, Join, Path, Stroke};
use usvg::tiny_skia_path::PathSegment;
use usvg::{BlendMode, ClipPath, Group, Node, PaintOrder};

use super::paint::painted;
use super::{Losses, SvgLoss};
use crate::fit::add_wound;
use crate::{Drawable, DrawableComposite, DrawableError, DrawablePath, ShapeStyle};

/// The converted tree may have this many levels. Drawing, copying and dropping it each call
/// themselves once for a level, on the stack of whoever does it.
const MAX_LEVELS: u32 = 128;
/// Points in all paths together. Clip paths count each time they are used.
const MAX_POINTS: usize = 8_000_000;
pub(super) fn affine(t: usvg::Transform) -> AffineTransform {
    let [a, b, c, d, e, f] = [t.sx, t.kx, t.tx, t.ky, t.sy, t.ty].map(f64::from);
    AffineTransform::new(a, b, c, d, e, f)
}

pub(super) struct Converter {
    losses: Losses,
    points: usize,
}

impl Converter {
    pub(super) fn new(losses: Losses) -> Self {
        Self { losses, points: 0 }
    }

    pub(super) fn document(&mut self, tree: &usvg::Tree) -> Result<Drawable, DrawableError> {
        self.tree(tree, 0)
    }

    fn tree(&mut self, tree: &usvg::Tree, level: u32) -> Result<Drawable, DrawableError> {
        let size = Rect::new(0.0, 0.0, tree.size().width(), tree.size().height());
        let mut children = DrawableComposite::new().with_content_area(size);
        self.children(tree.root(), &mut children, level + 1)?;
        Ok(children.into())
    }

    fn children(
        &mut self,
        group: &Group,
        out: &mut DrawableComposite,
        level: u32,
    ) -> Result<(), DrawableError> {
        if level > MAX_LEVELS {
            return Err(DrawableError::SvgTooComplex {
                limit: "128 levels of groups",
            });
        }
        for node in group.children() {
            let child = match node {
                Node::Group(group) => Some(self.group(group, level)?),
                Node::Path(path) => self.path(path)?,
                // Both were listed as lost while parsing.
                Node::Image(_) | Node::Text(_) => None,
            };
            if let Some(child) = child {
                out.add_child(child);
            }
        }
        Ok(())
    }

    fn group(&mut self, group: &Group, level: u32) -> Result<Drawable, DrawableError> {
        if !group.filters().is_empty() {
            self.losses.add(SvgLoss::Filter);
        }
        if group.mask().is_some() {
            self.losses.add(SvgLoss::Mask);
        }
        if group.blend_mode() != BlendMode::Normal {
            self.losses.add(SvgLoss::BlendMode);
        }
        // A clip path that is itself clipped becomes one more group for each clip.
        let mut clips = Vec::new();
        let mut next = group.clip_path();
        while let Some(clip) = next {
            clips.push(self.clip(clip)?);
            next = clip.clip_path();
        }
        let mut children = DrawableComposite::new();
        self.children(group, &mut children, level + 1 + clips.len() as u32)?;
        let mut drawable = Drawable::from(children);
        while let Some(clip) = clips.pop() {
            drawable.set_clip_path(Some(clip));
            if !clips.is_empty() {
                drawable = DrawableComposite::new().with_child(drawable).into();
            }
        }
        drawable.set_transform(affine(group.transform()));
        drawable.set_opacity(group.opacity().get());
        Ok(named(drawable, group.id()))
    }

    /// The union of the shapes of a clip path. No shapes give an empty path, which hides all.
    fn clip(&mut self, clip: &ClipPath) -> Result<Path, DrawableError> {
        let mut shapes = Vec::new();
        self.clip_shapes(clip.root(), &affine(clip.transform()), &mut shapes)?;
        if let [_] = shapes[..] {
            return Ok(shapes.remove(0));
        }
        let mut union = Path::new();
        for shape in &shapes {
            add_wound(shape, &mut union);
        }
        Ok(union)
    }

    fn clip_shapes(
        &mut self,
        group: &Group,
        outer: &AffineTransform,
        out: &mut Vec<Path>,
    ) -> Result<(), DrawableError> {
        let transform = affine(group.transform()).followed_by(outer);
        if group.clip_path().is_some() {
            self.losses.add(SvgLoss::NestedClip);
        }
        for node in group.children() {
            match node {
                Node::Group(group) => self.clip_shapes(group, &transform, out)?,
                Node::Path(path) if path.is_visible() => {
                    let rule = path
                        .fill()
                        .map_or_else(Default::default, |fill| fill.rule());
                    let shape = self.outline(path, rule)?;
                    out.push(shape.transformed(&transform));
                }
                Node::Path(_) | Node::Image(_) | Node::Text(_) => {}
            }
        }
        Ok(())
    }

    fn outline(&mut self, path: &usvg::Path, rule: usvg::FillRule) -> Result<Path, DrawableError> {
        self.points += path.data().points().len();
        if self.points > MAX_POINTS {
            return Err(DrawableError::SvgTooComplex {
                limit: "8 million points in its paths",
            });
        }
        let mut out = Path::new();
        for segment in path.data().segments() {
            match segment {
                PathSegment::MoveTo(p) => out.move_to(p.x, p.y),
                PathSegment::LineTo(p) => out.line_to(p.x, p.y),
                PathSegment::QuadTo(c, p) => out.quad_to(c.x, c.y, p.x, p.y),
                PathSegment::CubicTo(a, b, p) => out.cubic_to(a.x, a.y, b.x, b.y, p.x, p.y),
                PathSegment::Close => out.close(),
            }
        }
        out.set_fill_rule(match rule {
            usvg::FillRule::NonZero => FillRule::NonZero,
            usvg::FillRule::EvenOdd => FillRule::EvenOdd,
        });
        Ok(out)
    }

    fn path(&mut self, path: &usvg::Path) -> Result<Option<Drawable>, DrawableError> {
        if !path.is_visible() {
            return Ok(None);
        }
        let rule = path
            .fill()
            .map_or_else(Default::default, |fill| fill.rule());
        let outline = self.outline(path, rule)?;
        let fill = path.fill().and_then(|fill| {
            let opacity = fill.opacity().get();
            painted(fill.paint(), opacity, &self.losses)
        });
        let stroke = path.stroke().and_then(|stroke| {
            let opacity = stroke.opacity().get();
            let paint = painted(stroke.paint(), opacity, &self.losses)?;
            Some((line(stroke), paint))
        });
        if fill.is_none() && stroke.is_none() {
            return Ok(None);
        }

        let clear = FillType::from_colour(colours::TRANSPARENT_BLACK);
        let shape = |fill: Option<FillType>, stroke| {
            let mut style = ShapeStyle::filled(fill.unwrap_or(clear.clone()));
            style.set_stroke(stroke);
            Drawable::from(DrawablePath::new(outline.clone()).with_style(style))
        };
        let stroke_first = path.paint_order() == PaintOrder::StrokeAndFill;
        if !stroke_first || fill.is_none() || stroke.is_none() {
            return Ok(Some(named(shape(fill, stroke), path.id())));
        }
        let both = DrawableComposite::new()
            .with_child(shape(None, stroke))
            .with_child(shape(fill, None));
        Ok(Some(named(both.into(), path.id())))
    }
}

fn line(stroke: &usvg::Stroke) -> Stroke {
    let line = Stroke::new(stroke.width().get())
        .with_miter_limit(stroke.miterlimit().get())
        .with_cap(match stroke.linecap() {
            usvg::LineCap::Butt => Cap::Butt,
            usvg::LineCap::Round => Cap::Round,
            usvg::LineCap::Square => Cap::Square,
        })
        .with_join(match stroke.linejoin() {
            // SVG 2 falls back to a plain mitre where `arcs` is not supported.
            usvg::LineJoin::Miter | usvg::LineJoin::MiterClip => Join::Miter,
            usvg::LineJoin::Round => Join::Round,
            usvg::LineJoin::Bevel => Join::Bevel,
        });
    match stroke.dasharray() {
        Some(dashes) => line.with_dashes(dashes.iter().copied(), stroke.dashoffset()),
        None => line,
    }
}

/// Elements without an `id` have an empty one here.
fn named(mut drawable: Drawable, id: &str) -> Drawable {
    if !id.is_empty() {
        drawable.set_name(Some(id.into()));
    }
    drawable
}
