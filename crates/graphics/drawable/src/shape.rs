// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The two shapes, [`DrawablePath`] and [`DrawableRectangle`], and what they share:
//! [`ShapeStyle`].

use syrp_geom::{AffineTransform, Parallelogram, Point, Rect};
use syrp_gfx::{
    FillType, Graphics, PathExt, PathQuery, RectCorners, TOLERANCE_FOR_MEASUREMENT, colours,
    stroke_to_path,
};
use syrp_gfx_api::{Colour, Path, Stroke};

use crate::DrawableError;
use crate::extent::Extent;
use crate::image::onto;

/// How a shape is painted: a fill, and a stroke drawn over it.
///
/// For a shape without a fill, use a transparent one. The stroke's dashes are part of its
/// [`Stroke`]; a stroke of width 0 draws nothing.
/// ```
/// use syrp_drawable::ShapeStyle;
/// use syrp_gfx::{FillType, colours};
/// use syrp_gfx_api::Stroke;
/// let black = || FillType::from_colour(colours::BLACK);
/// let dashed = Stroke::new(1.0).with_dashes([4.0, 2.0], 0.0);
/// let outline = ShapeStyle::filled(FillType::from_colour(colours::TRANSPARENT_BLACK))
///     .with_stroke(dashed, black());
/// assert_eq!(outline.stroke_fill(), Some(&black()));
/// ```
#[doc(alias = "DrawableShape")]
#[derive(Clone, Debug, PartialEq)]
pub struct ShapeStyle {
    fill: FillType,
    stroke: Option<(Stroke, FillType)>,
}

impl Default for ShapeStyle {
    /// An opaque black fill and no stroke.
    fn default() -> Self {
        Self::filled(FillType::from_colour(colours::BLACK))
    }
}

impl ShapeStyle {
    /// Fills with `fill`, without a stroke.
    /// ```
    /// use syrp_gfx::{FillType, colours};
    /// let style = syrp_drawable::ShapeStyle::filled(FillType::from_colour(colours::RED));
    /// assert!(style.stroke().is_none());
    /// ```
    pub fn filled(fill: FillType) -> Self {
        Self { fill, stroke: None }
    }

    /// The fill.
    /// ```
    /// use syrp_gfx::{FillType, colours};
    /// let black = FillType::from_colour(colours::BLACK);
    /// assert_eq!(syrp_drawable::ShapeStyle::default().fill(), &black);
    /// ```
    #[doc(alias = "getFill")]
    pub fn fill(&self) -> &FillType {
        &self.fill
    }

    /// Changes the fill.
    /// ```
    /// use syrp_gfx::{FillType, colours};
    /// let mut style = syrp_drawable::ShapeStyle::default();
    /// style.set_fill(FillType::from_colour(colours::RED));
    /// assert_eq!(style.fill().colour(), Some(colours::RED));
    /// ```
    #[doc(alias = "setFill")]
    pub fn set_fill(&mut self, fill: FillType) {
        self.fill = fill;
    }

    /// The width, joins, caps and dashes of the stroke, if there is one.
    /// ```
    /// assert!(syrp_drawable::ShapeStyle::default().stroke().is_none());
    /// ```
    #[doc(alias = "getStrokeType")]
    #[doc(alias = "getDashLengths")]
    pub fn stroke(&self) -> Option<&Stroke> {
        self.stroke.as_ref().map(|(stroke, _)| stroke)
    }

    /// What the stroke is painted with, if there is one.
    /// ```
    /// assert!(syrp_drawable::ShapeStyle::default().stroke_fill().is_none());
    /// ```
    #[doc(alias = "getStrokeFill")]
    pub fn stroke_fill(&self) -> Option<&FillType> {
        self.stroke.as_ref().map(|(_, fill)| fill)
    }

    /// Changes the stroke and what it is painted with; `None` removes it.
    /// ```
    /// use syrp_drawable::ShapeStyle;
    /// use syrp_gfx::{FillType, colours};
    /// use syrp_gfx_api::Stroke;
    /// let mut style = ShapeStyle::default();
    /// style.set_stroke(Some((Stroke::new(2.0), FillType::from_colour(colours::RED))));
    /// assert_eq!(style.stroke(), Some(&Stroke::new(2.0)));
    /// ```
    #[doc(alias = "setStrokeType")]
    #[doc(alias = "setStrokeFill")]
    #[doc(alias = "setStrokeThickness")]
    #[doc(alias = "setDashLengths")]
    pub fn set_stroke(&mut self, stroke: Option<(Stroke, FillType)>) {
        self.stroke = stroke;
    }

    /// The same style with this stroke.
    /// ```
    /// use syrp_drawable::ShapeStyle;
    /// use syrp_gfx::{FillType, colours};
    /// use syrp_gfx_api::Stroke;
    /// let red = FillType::from_colour(colours::RED);
    /// assert!(ShapeStyle::default().with_stroke(Stroke::new(1.0), red).stroke().is_some());
    /// ```
    #[must_use]
    pub fn with_stroke(mut self, stroke: Stroke, fill: FillType) -> Self {
        self.stroke = Some((stroke, fill));
        self
    }

    /// The stroke, unless it draws nothing.
    pub(crate) fn visible_stroke(&self) -> Option<(&Stroke, &FillType)> {
        let (stroke, fill) = self.stroke.as_ref()?;
        (stroke.as_view().width() > 0.0 && !fill.is_invisible()).then_some((stroke, fill))
    }

    pub(crate) fn replace_colour(&mut self, from: Colour, to: Colour) -> bool {
        let mut found = false;
        let stroke = self.stroke.as_mut().map(|(_, fill)| fill);
        for fill in [Some(&mut self.fill), stroke].into_iter().flatten() {
            if fill.colour() == Some(from) {
                *fill = FillType::from_colour(to).with_opacity(fill.opacity());
                found = true;
            }
        }
        found
    }

    pub(crate) fn draw(
        &self,
        path: &Path,
        g: &mut Graphics<'_>,
        opacity: f32,
    ) -> Result<(), DrawableError> {
        let fill = (!self.fill.is_invisible()).then_some(&self.fill);
        let stroke = self.visible_stroke();
        // Where the stroke lies over the fill, the fill must not show through it.
        let layer = opacity < 1.0 && fill.is_some() && stroke.is_some();
        let opacity = if layer {
            g.begin_transparency_layer(opacity);
            1.0
        } else {
            opacity
        };
        let mut result = Ok(());
        let mut set = |g: &mut Graphics<'_>, fill: &FillType| {
            let faded = fill.clone().with_opacity(fill.opacity() * opacity);
            let set = g.set_fill_type(&faded);
            if set.is_err() {
                result = Err(DrawableError::UnusableTile);
            }
            set.is_ok()
        };
        if let Some(fill) = fill
            && set(g, fill)
        {
            g.fill_path(path, &AffineTransform::IDENTITY);
        }
        if let Some((stroke, fill)) = stroke
            && set(g, fill)
        {
            g.stroke_path(path, stroke, &AffineTransform::IDENTITY);
        }
        if layer {
            // The layer begun above is the last state saved.
            let _ = g.end_transparency_layer();
        }
        result
    }

    /// The box around `path` and its stroke after `transform`.
    pub(crate) fn extent(&self, path: &Path, transform: &AffineTransform) -> Extent {
        let tight = |path: &Path| Extent::of(path.transformed(transform).tight_bounds());
        let mut extent = tight(path);
        if let Some(outline) = self.stroke_outline(path, transform) {
            extent.add(tight(&outline));
        }
        extent
    }

    /// The outline of the visible stroke before `transform`, precise enough for after it.
    pub(crate) fn stroke_outline(&self, path: &Path, transform: &AffineTransform) -> Option<Path> {
        let (stroke, _) = self.visible_stroke()?;
        let tolerance = scaled_tolerance(TOLERANCE_FOR_MEASUREMENT, transform);
        let id = AffineTransform::IDENTITY;
        Some(stroke_to_path(path, stroke, &id, tolerance))
    }
}

/// The tolerance that becomes `tolerance` after `transform`. It has limits, so that an extreme
/// transform does not ask for millions of points.
pub(crate) fn scaled_tolerance(tolerance: f32, transform: &AffineTransform) -> f32 {
    let scale = transform.determinant().abs().sqrt();
    tolerance / scale.clamp(1.0e-3, 1.0e3) as f32
}

/// A shape with any outline.
///
/// The fill rule is the path's own.
/// ```
/// use syrp_drawable::{Drawable, DrawablePath};
/// use syrp_geom::Rect;
/// use syrp_gfx::PathExt;
/// let mut path = syrp_gfx_api::Path::new();
/// path.add_ellipse(Rect::new(0.0, 0.0, 8.0, 8.0));
/// let dot = Drawable::from(DrawablePath::new(path));
/// assert_eq!(dot.bounds(), Some(Rect::new(0.0, 0.0, 8.0, 8.0)));
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DrawablePath {
    path: Path,
    style: ShapeStyle,
}

impl DrawablePath {
    /// A shape with the outline `path`, filled with opaque black.
    /// ```
    /// let empty = syrp_drawable::DrawablePath::new(syrp_gfx_api::Path::new());
    /// assert!(empty.path().is_empty());
    /// ```
    pub fn new(path: Path) -> Self {
        Self {
            path,
            style: ShapeStyle::default(),
        }
    }

    /// The outline.
    /// ```
    /// assert!(syrp_drawable::DrawablePath::default().path().is_empty());
    /// ```
    #[doc(alias = "getPath")]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Changes the outline.
    /// ```
    /// let mut path = syrp_gfx_api::Path::new();
    /// path.line_to(5.0, 5.0);
    /// let mut shape = syrp_drawable::DrawablePath::default();
    /// shape.set_path(path.clone());
    /// assert_eq!(shape.path(), &path);
    /// ```
    #[doc(alias = "setPath")]
    pub fn set_path(&mut self, path: Path) {
        self.path = path;
    }

    /// The fill and stroke.
    /// ```
    /// use syrp_drawable::{DrawablePath, ShapeStyle};
    /// assert_eq!(DrawablePath::default().style(), &ShapeStyle::default());
    /// ```
    pub fn style(&self) -> &ShapeStyle {
        &self.style
    }

    /// The fill and stroke, to change.
    /// ```
    /// use syrp_gfx::{FillType, colours};
    /// let mut shape = syrp_drawable::DrawablePath::default();
    /// shape.style_mut().set_fill(FillType::from_colour(colours::RED));
    /// assert_eq!(shape.style().fill().colour(), Some(colours::RED));
    /// ```
    pub fn style_mut(&mut self) -> &mut ShapeStyle {
        &mut self.style
    }

    /// The same shape painted with `style`.
    /// ```
    /// use syrp_drawable::{DrawablePath, ShapeStyle};
    /// use syrp_gfx::{FillType, colours};
    /// let red = ShapeStyle::filled(FillType::from_colour(colours::RED));
    /// assert_eq!(DrawablePath::default().with_style(red.clone()).style(), &red);
    /// ```
    #[must_use]
    pub fn with_style(mut self, style: ShapeStyle) -> Self {
        self.style = style;
        self
    }
}

/// A rectangle, or any parallelogram, with corners that can be rounded.
/// ```
/// use syrp_drawable::DrawableRectangle;
/// use syrp_geom::{Point, Rect};
/// let button = DrawableRectangle::new(Rect::new(0.0, 0.0, 40.0, 20.0))
///     .with_corner_size(Point::new(4.0, 4.0));
/// assert_eq!(button.corner_size().x, 4.0);
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DrawableRectangle {
    rectangle: Parallelogram<f32>,
    corner_size: Point<f32>,
    style: ShapeStyle,
}

impl DrawableRectangle {
    /// A rectangle (a `Rect` or a [`Parallelogram`]) with square corners, filled with opaque
    /// black.
    /// ```
    /// use syrp_drawable::DrawableRectangle;
    /// use syrp_geom::{Parallelogram, Point};
    /// let slanted =
    ///     Parallelogram::new(Point::new(2.0, 0.0), Point::new(12.0, 0.0), Point::new(0.0, 5.0));
    /// assert_eq!(DrawableRectangle::new(slanted).rectangle(), slanted);
    /// ```
    pub fn new(rectangle: impl Into<Parallelogram<f32>>) -> Self {
        Self {
            rectangle: rectangle.into(),
            ..Self::default()
        }
    }

    /// The corners.
    /// ```
    /// assert_eq!(syrp_drawable::DrawableRectangle::default().rectangle().width(), 0.0);
    /// ```
    #[doc(alias = "getRectangle")]
    pub fn rectangle(&self) -> Parallelogram<f32> {
        self.rectangle
    }

    /// Moves the corners.
    /// ```
    /// use syrp_geom::Rect;
    /// let mut shape = syrp_drawable::DrawableRectangle::default();
    /// shape.set_rectangle(Rect::new(0.0, 0.0, 3.0, 4.0));
    /// assert_eq!(shape.rectangle().height(), 4.0);
    /// ```
    #[doc(alias = "setRectangle")]
    pub fn set_rectangle(&mut self, rectangle: impl Into<Parallelogram<f32>>) {
        self.rectangle = rectangle.into();
    }

    /// The radii of the corners, along the top edge (`x`) and the left edge (`y`).
    /// ```
    /// assert_eq!(syrp_drawable::DrawableRectangle::default().corner_size().y, 0.0);
    /// ```
    #[doc(alias = "getCornerSize")]
    pub fn corner_size(&self) -> Point<f32> {
        self.corner_size
    }

    /// Rounds the corners by `x` along the top edge and `y` along the left one, each limited to
    /// half the edge. If either is not above 0, the corners are square.
    /// ```
    /// use syrp_geom::{Point, Rect};
    /// let mut shape = syrp_drawable::DrawableRectangle::new(Rect::new(0.0, 0.0, 9.0, 9.0));
    /// shape.set_corner_size(Point::new(2.0, 1.0));
    /// assert_eq!(shape.corner_size(), Point::new(2.0, 1.0));
    /// ```
    #[doc(alias = "setCornerSize")]
    pub fn set_corner_size(&mut self, size: Point<f32>) {
        self.corner_size = size;
    }

    /// The same rectangle with [corners of this size](DrawableRectangle::set_corner_size).
    /// ```
    /// use syrp_drawable::DrawableRectangle;
    /// use syrp_geom::Point;
    /// let shape = DrawableRectangle::default().with_corner_size(Point::new(2.0, 2.0));
    /// assert_eq!(shape.corner_size().x, 2.0);
    /// ```
    #[must_use]
    pub fn with_corner_size(mut self, size: Point<f32>) -> Self {
        self.corner_size = size;
        self
    }

    /// The fill and stroke.
    /// ```
    /// assert!(syrp_drawable::DrawableRectangle::default().style().stroke().is_none());
    /// ```
    pub fn style(&self) -> &ShapeStyle {
        &self.style
    }

    /// The fill and stroke, to change.
    /// ```
    /// let mut shape = syrp_drawable::DrawableRectangle::default();
    /// shape.style_mut().set_stroke(None);
    /// ```
    pub fn style_mut(&mut self) -> &mut ShapeStyle {
        &mut self.style
    }

    /// The same rectangle painted with `style`.
    /// ```
    /// use syrp_drawable::{DrawableRectangle, ShapeStyle};
    /// let shape = DrawableRectangle::default().with_style(ShapeStyle::default());
    /// assert_eq!(shape, DrawableRectangle::default());
    /// ```
    #[must_use]
    pub fn with_style(mut self, style: ShapeStyle) -> Self {
        self.style = style;
        self
    }

    /// The outline: closed, and clockwise from the top left corner unless the parallelogram is
    /// mirrored.
    /// ```
    /// use syrp_drawable::DrawableRectangle;
    /// use syrp_geom::Rect;
    /// let area = Rect::new(1.0, 2.0, 3.0, 4.0);
    /// assert_eq!(DrawableRectangle::new(area).to_path().bounds(), Some(area));
    /// ```
    pub fn to_path(&self) -> Path {
        let (r, size) = (&self.rectangle, self.corner_size);
        let mut path = Path::new();
        let flat = Rect::new(0.0, 0.0, r.width() as f32, r.height() as f32);
        if size.x > 0.0 && size.y > 0.0 && !flat.is_empty() {
            path.add_rounded_rectangle_corners(flat, size.x, size.y, RectCorners::ALL);
            path.apply_transform(&onto(flat, r));
        } else {
            path.add_quadrilateral(r.top_left, r.top_right, r.bottom_right(), r.bottom_left);
        }
        path
    }
}
