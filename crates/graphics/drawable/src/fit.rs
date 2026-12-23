// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Fitting a drawable into an area, and its outline as one path.

use syrp_geom::{AffineTransform, Point, Rect, RectanglePlacement};
use syrp_gfx::{Graphics, PathExt, PathQuery};
use syrp_gfx_api::{Path, PathEl};

use crate::shape::ShapeStyle;
use crate::tree::Node;
use crate::{Drawable, DrawableError};

impl Drawable {
    /// Draws the tree so that its [`bounds`](Drawable::bounds) fit `area` as `placement` says,
    /// faded by `opacity` (0 to 1). A drawable whose bounds have no area draws nothing.
    ///
    /// The bounds are those of what is drawn. To keep the margins of an icon's grid, move its
    /// [content area](crate::DrawableComposite::content_area) with
    /// [`set_bounding_box`](crate::DrawableComposite::set_bounding_box) instead.
    ///
    /// # Errors
    /// As for [`draw`](Drawable::draw).
    /// ```
    /// use syrp_drawable::{Drawable, DrawableRectangle};
    /// use syrp_geom::{Rect, RectanglePlacement};
    /// let square = Drawable::from(DrawableRectangle::new(Rect::new(0.0, 0.0, 2.0, 2.0)));
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 100, 100));
    /// let area = Rect::new(10.0, 10.0, 40.0, 20.0);
    /// square.draw_within(&mut g, area, RectanglePlacement::CENTRED, 1.0)?;
    /// # Ok::<(), syrp_drawable::DrawableError>(())
    /// ```
    #[doc(alias = "drawWithin")]
    pub fn draw_within(
        &self,
        g: &mut Graphics<'_>,
        area: Rect<f32>,
        placement: RectanglePlacement,
        opacity: f32,
    ) -> Result<(), DrawableError> {
        match self.bounds() {
            Some(bounds) if !bounds.is_empty() => {
                self.draw(g, &placement.transform_to_fit(bounds, area), opacity)
            }
            _ => Ok(()),
        }
    }

    /// Replaces the transform with the one that fits the drawable, as it is without any
    /// transform, into `area`. If it has no area, the transform becomes the identity.
    /// ```
    /// use syrp_drawable::{Drawable, DrawableRectangle};
    /// use syrp_geom::{Rect, RectanglePlacement};
    /// let mut square = Drawable::from(DrawableRectangle::new(Rect::new(3.0, 3.0, 2.0, 2.0)));
    /// let area = Rect::new(10.0, 10.0, 40.0, 40.0);
    /// square.set_transform_to_fit(area, RectanglePlacement::CENTRED);
    /// assert_eq!(square.bounds(), Some(area));
    /// ```
    #[doc(alias = "setDrawableTransformToFit")]
    pub fn set_transform_to_fit(&mut self, area: Rect<f32>, placement: RectanglePlacement) {
        self.set_transform(AffineTransform::IDENTITY);
        let bounds = self.bounds().unwrap_or_default();
        self.set_transform(placement.transform_to_fit(bounds, area));
    }

    /// One path around everything the tree paints: the shapes with a visible fill, the outlines
    /// of visible strokes, and the boxes of images, after every transform. Filled with its
    /// non-zero rule it covers their union, holes included.
    ///
    /// Clip paths are ignored. Where the subpaths of one shape cross each other, or one crosses
    /// itself, and another shape lies over that place, a part of it can be left out.
    /// ```
    /// use syrp_drawable::{Drawable, DrawableRectangle};
    /// use syrp_geom::Rect;
    /// let area = Rect::new(1.0, 2.0, 3.0, 4.0);
    /// let outline = Drawable::from(DrawableRectangle::new(area)).outline_as_path();
    /// assert_eq!(outline.bounds(), Some(area));
    /// ```
    #[doc(alias = "getOutlineAsPath")]
    pub fn outline_as_path(&self) -> Path {
        let mut out = Path::new();
        self.add_outline(&AffineTransform::IDENTITY, &mut out);
        out
    }

    fn add_outline(&self, outer: &AffineTransform, out: &mut Path) {
        let transform = self.transform().followed_by(outer);
        let shape = |style: &ShapeStyle, path: &Path, out: &mut Path| {
            if !style.fill().is_invisible() {
                add_wound(&path.transformed(&transform), out);
            }
            if let Some(stroke) = style.stroke_outline(path, &transform) {
                // Its winding is above 0 everywhere, or below 0 if the transform mirrors it.
                let stroke = stroke.transformed(&transform);
                let mirrored = transform.determinant() < 0.0;
                let stroke = if mirrored { stroke.reversed() } else { stroke };
                out.add_path(&stroke, &AffineTransform::IDENTITY);
            }
        };
        match self.node() {
            Node::Composite(composite) => {
                let transform = composite.placement().followed_by(&transform);
                for child in composite.children() {
                    child.add_outline(&transform, out);
                }
            }
            Node::Path(path) => shape(path.style(), path.path(), out),
            Node::Rectangle(rectangle) => shape(rectangle.style(), &rectangle.to_path(), out),
            Node::Image(image) => add_wound(&image.outline().transformed(&transform), out),
        }
    }
}

/// Appends `path` with its subpaths turned so that what it fills, under its own rule, has a
/// winding number of 1 and the rest 0. Paths like that can be laid over each other under the
/// non-zero rule without cancelling out.
pub(crate) fn add_wound(path: &Path, out: &mut Path) {
    for part in subpaths(path) {
        let Some((edge, normal, size)) = longest_edge(&part) else {
            continue;
        };
        let step = size * 1.0e-3;
        let filled = |side: f32| {
            let probe = Point::new(edge.x + normal.x * side, edge.y + normal.y * side);
            path.contains(probe, step * 0.1)
        };
        // Clockwise on screen, the inside is on the right of the direction of travel.
        let turned = match (filled(step), filled(-step)) {
            (true, false) => part,
            (false, true) => part.reversed(),
            // An edge inside the filled area, or a line without an inside.
            _ => continue,
        };
        out.add_path(&turned, &AffineTransform::IDENTITY);
    }
}

fn subpaths(path: &Path) -> Vec<Path> {
    let mut parts: Vec<Path> = Vec::new();
    for element in path.as_view().elements() {
        if matches!(element, PathEl::MoveTo(_)) || parts.is_empty() {
            parts.push(Path::new());
        }
        let Some(part) = parts.last_mut() else {
            continue;
        };
        match element {
            PathEl::MoveTo(p) => part.move_to(p.x, p.y),
            PathEl::LineTo(p) => part.line_to(p.x, p.y),
            PathEl::QuadTo(c, p) => part.quad_to(c.x, c.y, p.x, p.y),
            PathEl::CubicTo(a, b, p) => part.cubic_to(a.x, a.y, b.x, b.y, p.x, p.y),
            PathEl::Close => part.close(),
        }
    }
    parts
}

/// The middle of the longest straight piece of a subpath, the unit vector to its right, and the
/// length of the longer side of the subpath's box.
fn longest_edge(part: &Path) -> Option<(Point<f32>, Point<f32>, f32)> {
    let bounds = part.bounds()?;
    let size = bounds.width().max(bounds.height());
    if !(size > 0.0 && size.is_finite()) {
        return None;
    }
    let mut closed = part.clone();
    closed.close();
    let lines = closed.flatten(&AffineTransform::IDENTITY, size * 1.0e-4);
    let edges = lines.map(|line| (line.start(), line.end()));
    let (from, to) = edges.max_by(|a, b| {
        let length = |e: &(Point<f32>, Point<f32>)| e.0.distance_from(e.1);
        length(a).total_cmp(&length(b))
    })?;
    let (along, length) = (to - from, from.distance_from(to) as f32);
    let middle = Point::new((from.x + to.x) * 0.5, (from.y + to.y) * 0.5);
    let right = Point::new(-along.y / length, along.x / length);
    (length > 0.0).then_some((middle, right, size))
}
