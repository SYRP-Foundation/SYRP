// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! From `usvg`'s tree to drawables.

use std::collections::HashMap;
use std::sync::Arc;

use syrp_geom::{AffineTransform, Rect};
use syrp_gfx::{FillType, PathExt, PathQuery, TOLERANCE_FOR_MEASUREMENT, colours, stroke_to_path};
use syrp_gfx_api::{Cap, FillRule, Join, Path, ResamplingQuality, Stroke};
use syrp_image::Image;
use usvg::tiny_skia_path::PathSegment;
use usvg::{BlendMode, ClipPath, Group, ImageKind, ImageRendering, Node, PaintOrder};

use super::paint::{Painted, painted};
use super::{Losses, SvgLoss};
use crate::fit::add_wound;
use crate::shape::scaled_tolerance;
use crate::{Drawable, DrawableComposite, DrawableError, DrawableImage, DrawablePath, ShapeStyle};

/// The converted tree may have this many levels. Drawing, copying and dropping it each call
/// themselves once for a level, on the stack of whoever does it.
const MAX_LEVELS: u32 = 128;
/// Points in all paths together. Clip paths count each time they are used.
const MAX_POINTS: usize = 8_000_000;
/// Pixels in all embedded images together.
const MAX_PIXELS: f64 = (1u32 << 26) as f64;

pub(super) fn affine(t: usvg::Transform) -> AffineTransform {
    let [a, b, c, d, e, f] = [t.sx, t.kx, t.tx, t.ky, t.sy, t.ty].map(f64::from);
    AffineTransform::new(a, b, c, d, e, f)
}

pub(super) struct Converter {
    losses: Losses,
    points: usize,
    pixels: f64,
    /// Decoded images by the address of their data, which the parser's tree keeps alive.
    images: HashMap<usize, Option<Image>>,
}

impl Converter {
    pub(super) fn new(losses: Losses) -> Self {
        Self {
            losses,
            points: 0,
            pixels: 0.0,
            images: HashMap::new(),
        }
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
                Node::Image(image) => self.image(image, level)?,
                Node::Text(text) => {
                    let shapes = self.group(text.flattened(), level)?;
                    Some(named(shapes, text.id()))
                }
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
                Node::Text(text) => self.clip_shapes(text.flattened(), &transform, out)?,
                Node::Path(path) if path.is_visible() => {
                    let rule = path
                        .fill()
                        .map_or_else(Default::default, |fill| fill.rule());
                    let shape = self.outline(path, rule)?;
                    out.push(shape.transformed(&transform));
                }
                Node::Path(_) | Node::Image(_) => {}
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
        let area = outline.bounds().unwrap_or_default();
        let fill = path
            .fill()
            .and_then(|fill| painted(fill.paint(), fill.opacity().get(), area, &self.losses));
        let stroke = path.stroke().and_then(|stroke| {
            // A corner reaches out by the miter limit at most, a square cap by the diagonal.
            let reach = stroke.miterlimit().get().max(1.5) * stroke.width().get() * 0.5;
            let area = area.expanded(reach, reach);
            let painted = painted(stroke.paint(), stroke.opacity().get(), area, &self.losses)?;
            Some((line(stroke), painted))
        });

        let stroke_first = path.paint_order() == PaintOrder::StrokeAndFill;
        let plain = |painted: &Painted| painted.around.is_none();
        let one_shape = match (&fill, &stroke) {
            (Some(fill), Some((_, stroke))) => plain(fill) && plain(stroke) && !stroke_first,
            (None, Some((_, stroke))) => plain(stroke),
            (Some(fill), None) => plain(fill),
            (None, None) => return Ok(None),
        };
        let clear = || FillType::from_colour(colours::TRANSPARENT_BLACK);
        if one_shape {
            let mut style = ShapeStyle::filled(fill.map_or_else(clear, |fill| fill.fill));
            style.set_stroke(stroke.map(|(line, painted)| (line, painted.fill)));
            let shape = DrawablePath::new(outline).with_style(style);
            return Ok(Some(named(shape.into(), path.id())));
        }

        let fill = fill.map(|fill| shape_in(&outline, fill));
        let stroke = stroke.map(|(line, painted)| {
            if painted.around.is_some() {
                let seen = affine(path.abs_transform());
                let tolerance = scaled_tolerance(TOLERANCE_FOR_MEASUREMENT, &seen);
                let id = AffineTransform::IDENTITY;
                shape_in(&stroke_to_path(&outline, &line, &id, tolerance), painted)
            } else {
                let style = ShapeStyle::filled(clear()).with_stroke(line, painted.fill);
                DrawablePath::new(outline.clone()).with_style(style).into()
            }
        });
        let mut parts = [fill, stroke];
        if stroke_first {
            parts.reverse();
        }
        let mut both = DrawableComposite::new();
        for part in parts.into_iter().flatten() {
            both.add_child(part);
        }
        Ok(Some(named(both.into(), path.id())))
    }

    fn image(
        &mut self,
        image: &usvg::Image,
        level: u32,
    ) -> Result<Option<Drawable>, DrawableError> {
        if !image.is_visible() {
            return Ok(None);
        }
        let data = match image.kind() {
            ImageKind::SVG(tree) => {
                let mut frame = Path::new();
                let size = tree.size();
                frame.add_rectangle(Rect::new(0.0, 0.0, size.width(), size.height()));
                let picture = self.tree(tree, level + 1)?.with_clip_path(frame);
                return Ok(Some(named(picture, image.id())));
            }
            ImageKind::JPEG(data)
            | ImageKind::PNG(data)
            | ImageKind::GIF(data)
            | ImageKind::WEBP(data) => data,
        };
        let key = Arc::as_ptr(data) as usize;
        if !self.images.contains_key(&key) {
            // The size comes from the file's header, so nothing has been decoded yet.
            self.pixels += f64::from(image.size().width()) * f64::from(image.size().height());
            if self.pixels > MAX_PIXELS {
                return Err(DrawableError::SvgTooComplex {
                    limit: "64 million pixels in its images",
                });
            }
            self.images
                .insert(key, syrp_image::load_from_bytes(data).ok());
        }
        let Some(pixels) = self.images.get(&key).cloned().flatten() else {
            self.losses.add(SvgLoss::Image);
            return Ok(None);
        };
        let quality = match image.rendering_mode() {
            ImageRendering::OptimizeQuality | ImageRendering::Smooth => ResamplingQuality::High,
            _ => ResamplingQuality::Low,
        };
        let picture = DrawableImage::new(pixels).with_resampling_quality(quality);
        Ok(Some(named(picture.into(), image.id())))
    }
}

/// The shape `path` with a fill that may be in other coordinates.
fn shape_in(path: &Path, painted: Painted) -> Drawable {
    let around = painted.around.unwrap_or(AffineTransform::IDENTITY);
    // Fills whose transform cannot be undone were left out before.
    let back = around.inverted().unwrap_or(AffineTransform::IDENTITY);
    let shape = DrawablePath::new(path.transformed(&back));
    let shape = shape.with_style(ShapeStyle::filled(painted.fill));
    Drawable::from(shape).with_transform(around)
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
