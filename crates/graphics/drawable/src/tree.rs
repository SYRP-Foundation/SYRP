// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`Drawable`], the node of the tree, and [`DrawableComposite`], the kind that has children.

use syrp_geom::{AffineTransform, Parallelogram, Rect};
use syrp_gfx::{Graphics, PathQuery};
use syrp_gfx_api::{Colour, Path};
use syrp_image::{Image, ImageRegistry};

use crate::extent::Extent;
use crate::image::onto;
use crate::{DrawableError, DrawableImage, DrawablePath, DrawableRectangle};

/// An opacity: 0 to 1, with NaN as 0.
pub(crate) fn unit(value: f32) -> f32 {
    // The comparison is false for NaN.
    if value > 0.0 { value.min(1.0) } else { 0.0 }
}

/// Which kind of drawable a [`Drawable`] is.
/// ```
/// use syrp_drawable::{Drawable, DrawableComposite, DrawableKind};
/// assert_eq!(Drawable::from(DrawableComposite::new()).kind(), DrawableKind::Composite);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DrawableKind {
    /// A [`DrawableComposite`].
    Composite,
    /// A [`DrawablePath`].
    Path,
    /// A [`DrawableRectangle`].
    Rectangle,
    /// A [`DrawableImage`].
    Image,
}

#[derive(Clone, Debug)]
pub(crate) enum Node {
    Composite(DrawableComposite),
    Path(Box<DrawablePath>),
    Rectangle(DrawableRectangle),
    Image(DrawableImage),
}

/// A picture, or a part of one: a composite, path, rectangle or image, with a name, a transform,
/// an opacity and a clip path.
///
/// Make one from any of the four kinds with `from`. A clone is deep: changing it leaves the
/// original as it was. (Image pixels are shared until one side writes to them.)
///
/// Coordinates go through the node's own [transform](Drawable::transform) first, then through
/// that of the composite it is in. The clip path is in the coordinates of the node's contents,
/// so the transform moves both together.
///
/// Drawing, measuring and dropping a tree recurse into it, so do not nest thousands of
/// composites.
/// ```
/// use syrp_drawable::{Drawable, DrawableRectangle};
/// use syrp_geom::{AffineTransform, Rect};
/// let square = Drawable::from(DrawableRectangle::new(Rect::new(0.0, 0.0, 2.0, 2.0)))
///     .with_transform(AffineTransform::scale(5.0, 5.0));
/// assert_eq!(square.bounds(), Some(Rect::new(0.0, 0.0, 10.0, 10.0)));
/// ```
#[derive(Clone, Debug)]
pub struct Drawable {
    name: Option<String>,
    transform: AffineTransform,
    opacity: f32,
    clip: Option<Path>,
    node: Node,
}

impl Drawable {
    fn new(node: Node) -> Self {
        Self {
            name: None,
            transform: AffineTransform::IDENTITY,
            opacity: 1.0,
            clip: None,
            node,
        }
    }

    pub(crate) fn node(&self) -> &Node {
        &self.node
    }

    /// Which kind this is.
    /// ```
    /// use syrp_drawable::{Drawable, DrawableKind, DrawablePath};
    /// assert_eq!(Drawable::from(DrawablePath::default()).kind(), DrawableKind::Path);
    /// ```
    #[doc(alias = "isImage")]
    pub fn kind(&self) -> DrawableKind {
        match self.node {
            Node::Composite(_) => DrawableKind::Composite,
            Node::Path(_) => DrawableKind::Path,
            Node::Rectangle(_) => DrawableKind::Rectangle,
            Node::Image(_) => DrawableKind::Image,
        }
    }

    /// The composite, if this is one.
    /// ```
    /// use syrp_drawable::{Drawable, DrawableComposite};
    /// assert!(Drawable::from(DrawableComposite::new()).as_composite().is_some());
    /// ```
    pub fn as_composite(&self) -> Option<&DrawableComposite> {
        match &self.node {
            Node::Composite(composite) => Some(composite),
            _ => None,
        }
    }

    /// The composite, to change.
    /// ```
    /// use syrp_drawable::{Drawable, DrawableComposite, DrawablePath};
    /// let mut group = Drawable::from(DrawableComposite::new());
    /// group.as_composite_mut().unwrap().add_child(DrawablePath::default());
    /// ```
    pub fn as_composite_mut(&mut self) -> Option<&mut DrawableComposite> {
        match &mut self.node {
            Node::Composite(composite) => Some(composite),
            _ => None,
        }
    }

    /// The path, if this is one.
    /// ```
    /// use syrp_drawable::{Drawable, DrawablePath};
    /// assert!(Drawable::from(DrawablePath::default()).as_path().is_some());
    /// ```
    pub fn as_path(&self) -> Option<&DrawablePath> {
        match &self.node {
            Node::Path(path) => Some(path),
            _ => None,
        }
    }

    /// The path, to change.
    /// ```
    /// use syrp_drawable::{Drawable, DrawablePath};
    /// assert!(Drawable::from(DrawablePath::default()).as_path_mut().is_some());
    /// ```
    pub fn as_path_mut(&mut self) -> Option<&mut DrawablePath> {
        match &mut self.node {
            Node::Path(path) => Some(path),
            _ => None,
        }
    }

    /// The rectangle, if this is one.
    /// ```
    /// use syrp_drawable::{Drawable, DrawablePath};
    /// assert!(Drawable::from(DrawablePath::default()).as_rectangle().is_none());
    /// ```
    pub fn as_rectangle(&self) -> Option<&DrawableRectangle> {
        match &self.node {
            Node::Rectangle(rectangle) => Some(rectangle),
            _ => None,
        }
    }

    /// The rectangle, to change.
    /// ```
    /// use syrp_drawable::{Drawable, DrawableRectangle};
    /// assert!(Drawable::from(DrawableRectangle::default()).as_rectangle_mut().is_some());
    /// ```
    pub fn as_rectangle_mut(&mut self) -> Option<&mut DrawableRectangle> {
        match &mut self.node {
            Node::Rectangle(rectangle) => Some(rectangle),
            _ => None,
        }
    }

    /// The image, if this is one.
    /// ```
    /// use syrp_drawable::{Drawable, DrawablePath};
    /// assert!(Drawable::from(DrawablePath::default()).as_image().is_none());
    /// ```
    pub fn as_image(&self) -> Option<&DrawableImage> {
        match &self.node {
            Node::Image(image) => Some(image),
            _ => None,
        }
    }

    /// The image, to change.
    /// ```
    /// use syrp_drawable::{Drawable, DrawableImage};
    /// let mut picture = Drawable::from(DrawableImage::new(syrp_image::Image::null()));
    /// assert!(picture.as_image_mut().is_some());
    /// ```
    pub fn as_image_mut(&mut self) -> Option<&mut DrawableImage> {
        match &mut self.node {
            Node::Image(image) => Some(image),
            _ => None,
        }
    }

    /// The name, if it has one. Names need not be unique.
    /// ```
    /// use syrp_drawable::{Drawable, DrawablePath};
    /// assert_eq!(Drawable::from(DrawablePath::default()).name(), None);
    /// ```
    #[doc(alias = "getName")]
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Changes or removes the name.
    /// ```
    /// use syrp_drawable::{Drawable, DrawablePath};
    /// let mut needle = Drawable::from(DrawablePath::default());
    /// needle.set_name(Some("needle".into()));
    /// assert_eq!(needle.name(), Some("needle"));
    /// ```
    #[doc(alias = "setName")]
    pub fn set_name(&mut self, name: Option<String>) {
        self.name = name;
    }

    /// The same drawable with a name.
    /// ```
    /// use syrp_drawable::{Drawable, DrawablePath};
    /// assert_eq!(Drawable::from(DrawablePath::default()).with_name("dial").name(), Some("dial"));
    /// ```
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Where the drawable is placed in the coordinates around it. The identity at first.
    /// ```
    /// use syrp_drawable::{Drawable, DrawablePath};
    /// assert!(Drawable::from(DrawablePath::default()).transform().is_identity());
    /// ```
    #[doc(alias = "getDrawableTransform")]
    pub fn transform(&self) -> AffineTransform {
        self.transform
    }

    /// Replaces the transform.
    /// ```
    /// use syrp_drawable::{Drawable, DrawablePath};
    /// use syrp_geom::AffineTransform;
    /// let mut needle = Drawable::from(DrawablePath::default());
    /// needle.set_transform(AffineTransform::rotation(1.0));
    /// assert!(!needle.transform().is_identity());
    /// ```
    #[doc(alias = "setDrawableTransform")]
    pub fn set_transform(&mut self, transform: AffineTransform) {
        self.transform = transform;
    }

    /// The same drawable with this transform instead of its own.
    /// ```
    /// use syrp_drawable::{Drawable, DrawablePath};
    /// use syrp_geom::AffineTransform;
    /// let moved = AffineTransform::translation(5.0, 0.0);
    /// assert_eq!(Drawable::from(DrawablePath::default()).with_transform(moved).transform(), moved);
    /// ```
    #[must_use]
    pub fn with_transform(mut self, transform: AffineTransform) -> Self {
        self.transform = transform;
        self
    }

    /// The opacity, 0 to 1. 1 at first.
    /// ```
    /// use syrp_drawable::{Drawable, DrawablePath};
    /// assert_eq!(Drawable::from(DrawablePath::default()).opacity(), 1.0);
    /// ```
    pub fn opacity(&self) -> f32 {
        self.opacity
    }

    /// Sets the opacity (clamped to 0 to 1; NaN is 0). It applies to the finished drawable: the
    /// parts of a composite do not show through each other, nor does a fill through its stroke.
    /// ```
    /// use syrp_drawable::{Drawable, DrawablePath};
    /// let mut ghost = Drawable::from(DrawablePath::default());
    /// ghost.set_opacity(0.5);
    /// assert_eq!(ghost.opacity(), 0.5);
    /// ```
    #[doc(alias = "setOpacity")]
    pub fn set_opacity(&mut self, opacity: f32) {
        self.opacity = unit(opacity);
    }

    /// The same drawable with [this opacity](Drawable::set_opacity).
    /// ```
    /// use syrp_drawable::{Drawable, DrawablePath};
    /// assert_eq!(Drawable::from(DrawablePath::default()).with_opacity(7.0).opacity(), 1.0);
    /// ```
    #[must_use]
    pub fn with_opacity(mut self, opacity: f32) -> Self {
        self.set_opacity(opacity);
        self
    }

    /// The shape outside which nothing is drawn, if there is one.
    /// ```
    /// use syrp_drawable::{Drawable, DrawablePath};
    /// assert!(Drawable::from(DrawablePath::default()).clip_path().is_none());
    /// ```
    pub fn clip_path(&self) -> Option<&Path> {
        self.clip.as_ref()
    }

    /// Limits drawing to the inside of `path`, under its fill rule; `None` removes the limit. An
    /// empty path hides everything.
    /// ```
    /// use syrp_drawable::{Drawable, DrawablePath};
    /// let mut hidden = Drawable::from(DrawablePath::default());
    /// hidden.set_clip_path(Some(syrp_gfx_api::Path::new()));
    /// assert!(hidden.clip_path().is_some());
    /// ```
    #[doc(alias = "setClipPath")]
    pub fn set_clip_path(&mut self, path: Option<Path>) {
        self.clip = path;
    }

    /// The same drawable [clipped](Drawable::set_clip_path) to `path`.
    /// ```
    /// use syrp_drawable::{Drawable, DrawableRectangle};
    /// use syrp_geom::Rect;
    /// use syrp_gfx::PathExt;
    /// let mut left = syrp_gfx_api::Path::new();
    /// left.add_rectangle(Rect::new(0.0, 0.0, 5.0, 10.0));
    /// let area = Rect::new(0.0, 0.0, 10.0, 10.0);
    /// let half = Drawable::from(DrawableRectangle::new(area)).with_clip_path(left);
    /// assert_eq!(half.bounds(), Some(Rect::new(0.0, 0.0, 5.0, 10.0)));
    /// ```
    #[must_use]
    pub fn with_clip_path(mut self, path: Path) -> Self {
        self.clip = Some(path);
        self
    }

    /// Draws the tree. Everything is moved by `transform`, after the drawable's own, and faded
    /// by `opacity` (0 to 1) on top of its own. The state of `g` is the same afterwards.
    ///
    /// Images are recorded by handle, so the renderer needs their pixels: see
    /// [`register_images`](Drawable::register_images).
    ///
    /// # Errors
    /// [`DrawableError::UnusableTile`] if a fill or stroke with a tiled image had to be left
    /// out. Everything else is drawn all the same.
    /// ```
    /// use syrp_drawable::{Drawable, DrawableRectangle};
    /// use syrp_geom::{AffineTransform, Rect};
    /// let square = Drawable::from(DrawableRectangle::new(Rect::new(0.0, 0.0, 9.0, 9.0)));
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 50, 50));
    /// square.draw(&mut g, &AffineTransform::IDENTITY, 1.0)?;
    /// drop(g);
    /// assert_eq!(list.len(), 1);
    /// # Ok::<(), syrp_drawable::DrawableError>(())
    /// ```
    #[doc(alias = "drawAt")]
    pub fn draw(
        &self,
        g: &mut Graphics<'_>,
        transform: &AffineTransform,
        opacity: f32,
    ) -> Result<(), DrawableError> {
        let opacity = unit(opacity) * self.opacity;
        if opacity <= 0.0 {
            return Ok(());
        }
        let mut g = g.scoped_save_state();
        g.add_transform(&self.transform.followed_by(transform));
        if let Some(clip) = &self.clip {
            g.reduce_clip_region_to_path(clip, &AffineTransform::IDENTITY);
        }
        if g.is_clip_empty() {
            return Ok(());
        }
        match &self.node {
            Node::Composite(composite) => composite.draw(&mut g, opacity),
            Node::Path(shape) => shape.style().draw(shape.path(), &mut g, opacity),
            Node::Rectangle(shape) => shape.style().draw(&shape.to_path(), &mut g, opacity),
            Node::Image(image) => {
                image.draw(&mut g, opacity);
                Ok(())
            }
        }
    }

    /// The box around everything that is drawn, strokes included, after the drawable's
    /// transform; `None` if there is nothing. A clip path cuts it down to the clip's own box. A
    /// path counts even where its fill is transparent, but an invisible stroke does not.
    /// ```
    /// use syrp_drawable::{Drawable, DrawableComposite};
    /// assert_eq!(Drawable::from(DrawableComposite::new()).bounds(), None);
    /// ```
    #[doc(alias = "getDrawableBounds")]
    pub fn bounds(&self) -> Option<Rect<f32>> {
        self.extent(&AffineTransform::IDENTITY).rect()
    }

    fn extent(&self, outer: &AffineTransform) -> Extent {
        let transform = self.transform.followed_by(outer);
        let tight = |path: &Path| Extent::of(path.transformed(&transform).tight_bounds());
        let extent = match &self.node {
            Node::Composite(composite) => {
                let transform = composite.placement().followed_by(&transform);
                let mut all = Extent::default();
                for child in &composite.children {
                    all.add(child.extent(&transform));
                }
                all
            }
            Node::Path(shape) => shape.style().extent(shape.path(), &transform),
            Node::Rectangle(shape) => shape.style().extent(&shape.to_path(), &transform),
            Node::Image(image) => tight(&image.outline()),
        };
        match &self.clip {
            Some(clip) => extent.intersect(tight(clip)),
            None => extent,
        }
    }

    /// Changes every solid fill and stroke in the tree that is exactly `from`, alpha included,
    /// to `to`. Returns whether there were any. Gradients, tiled images and image overlays are
    /// left alone.
    /// ```
    /// use syrp_drawable::{Drawable, DrawablePath};
    /// use syrp_gfx::colours::{BLACK, WHITE};
    /// let mut icon = Drawable::from(DrawablePath::default());
    /// assert!(icon.replace_colour(BLACK, WHITE));
    /// assert!(!icon.replace_colour(BLACK, WHITE));
    /// ```
    #[doc(alias = "replaceColour")]
    pub fn replace_colour(&mut self, from: Colour, to: Colour) -> bool {
        match &mut self.node {
            Node::Composite(composite) => {
                let mut found = false;
                for child in &mut composite.children {
                    found |= child.replace_colour(from, to);
                }
                found
            }
            Node::Path(shape) => shape.style_mut().replace_colour(from, to),
            Node::Rectangle(shape) => shape.style_mut().replace_colour(from, to),
            Node::Image(_) => false,
        }
    }

    /// Every image in the tree, in the order they are drawn; null images are left out.
    /// ```
    /// use syrp_drawable::{Drawable, DrawablePath};
    /// assert!(Drawable::from(DrawablePath::default()).images().is_empty());
    /// ```
    pub fn images(&self) -> Vec<&Image> {
        fn collect<'a>(drawable: &'a Drawable, out: &mut Vec<&'a Image>) {
            match &drawable.node {
                Node::Composite(composite) => {
                    for child in &composite.children {
                        collect(child, out);
                    }
                }
                Node::Image(image) if !image.image().is_null() => out.push(image.image()),
                _ => {}
            }
        }
        let mut out = Vec::new();
        collect(self, &mut out);
        out
    }

    /// Registers every image in the tree, so that a renderer that uses `registry` finds what
    /// [`draw`](Drawable::draw) recorded. The registry does not keep images alive: the drawable
    /// has to exist until the list is rendered. Call this again after an image has changed.
    /// ```
    /// use syrp_drawable::{Drawable, DrawableImage};
    /// use syrp_image::{Image, ImageRegistry, PixelFormat};
    /// let registry = ImageRegistry::new();
    /// let logo = Drawable::from(DrawableImage::new(Image::new(PixelFormat::Argb, 4, 4, true)?));
    /// logo.register_images(&registry);
    /// assert_eq!(registry.len(), 1);
    /// # Ok::<(), syrp_image::ImageError>(())
    /// ```
    pub fn register_images(&self, registry: &ImageRegistry) {
        for image in self.images() {
            let _ = registry.handle_for(image);
        }
    }
}

impl From<DrawableComposite> for Drawable {
    fn from(composite: DrawableComposite) -> Self {
        Self::new(Node::Composite(composite))
    }
}

impl From<DrawablePath> for Drawable {
    fn from(path: DrawablePath) -> Self {
        Self::new(Node::Path(Box::new(path)))
    }
}

impl From<DrawableRectangle> for Drawable {
    fn from(rectangle: DrawableRectangle) -> Self {
        Self::new(Node::Rectangle(rectangle))
    }
}

impl From<DrawableImage> for Drawable {
    fn from(image: DrawableImage) -> Self {
        Self::new(Node::Image(image))
    }
}

/// A group of drawables, drawn in order: the first at the back.
///
/// Its content area is the part of the children's coordinates that the picture is meant to
/// fill, such as an icon's 24 by 24 grid. With a bounding box as well, the children are moved
/// and stretched so that the content area lands on the box. The content area clips nothing.
/// ```
/// use syrp_drawable::{Drawable, DrawableComposite, DrawableRectangle};
/// use syrp_geom::Rect;
/// let icon = DrawableComposite::new()
///     .with_child(DrawableRectangle::new(Rect::new(6.0, 6.0, 12.0, 12.0)))
///     .with_content_area(Rect::new(0.0, 0.0, 24.0, 24.0))
///     .with_bounding_box(Rect::new(100.0, 100.0, 48.0, 48.0));
/// assert_eq!(Drawable::from(icon).bounds(), Some(Rect::new(112.0, 112.0, 24.0, 24.0)));
/// ```
#[derive(Clone, Debug, Default)]
pub struct DrawableComposite {
    children: Vec<Drawable>,
    content_area: Option<Rect<f32>>,
    bounding_box: Option<Parallelogram<f32>>,
}

impl DrawableComposite {
    /// An empty group.
    /// ```
    /// assert!(syrp_drawable::DrawableComposite::new().children().is_empty());
    /// ```
    pub fn new() -> Self {
        Self::default()
    }

    /// The children, in the order they are drawn.
    /// ```
    /// use syrp_drawable::{DrawableComposite, DrawablePath};
    /// let group = DrawableComposite::new().with_child(DrawablePath::default());
    /// assert_eq!(group.children().len(), 1);
    /// ```
    #[doc(alias = "getChild")]
    #[doc(alias = "getNumChildren")]
    pub fn children(&self) -> &[Drawable] {
        &self.children
    }

    /// The children, to change, reorder, add to or remove from.
    /// ```
    /// use syrp_drawable::{DrawableComposite, DrawablePath};
    /// let mut group = DrawableComposite::new().with_child(DrawablePath::default());
    /// group.children_mut().remove(0);
    /// assert!(group.children().is_empty());
    /// ```
    pub fn children_mut(&mut self) -> &mut Vec<Drawable> {
        &mut self.children
    }

    /// Adds a child in front of the others.
    /// ```
    /// use syrp_drawable::{DrawableComposite, DrawablePath};
    /// let mut group = DrawableComposite::new();
    /// group.add_child(DrawablePath::default());
    /// ```
    #[doc(alias = "addChild")]
    pub fn add_child(&mut self, child: impl Into<Drawable>) {
        self.children.push(child.into());
    }

    /// The same group with one more child in front.
    /// ```
    /// use syrp_drawable::{Drawable, DrawableComposite, DrawablePath};
    /// let group = DrawableComposite::new()
    ///     .with_child(DrawablePath::default())
    ///     .with_child(Drawable::from(DrawablePath::default()).with_name("front"));
    /// assert_eq!(group.children()[1].name(), Some("front"));
    /// ```
    #[must_use]
    pub fn with_child(mut self, child: impl Into<Drawable>) -> Self {
        self.add_child(child);
        self
    }

    /// The part of the children's coordinates that the picture is meant to fill, if it was set.
    /// ```
    /// assert_eq!(syrp_drawable::DrawableComposite::new().content_area(), None);
    /// ```
    #[doc(alias = "getContentArea")]
    pub fn content_area(&self) -> Option<Rect<f32>> {
        self.content_area
    }

    /// The same group with this content area.
    /// ```
    /// use syrp_geom::Rect;
    /// let grid = Rect::new(0.0, 0.0, 24.0, 24.0);
    /// let icon = syrp_drawable::DrawableComposite::new().with_content_area(grid);
    /// assert_eq!(icon.content_area(), Some(grid));
    /// ```
    #[doc(alias = "setContentArea")]
    #[must_use]
    pub fn with_content_area(mut self, area: Rect<f32>) -> Self {
        self.content_area = Some(area);
        self
    }

    /// Where the content area is drawn, if it was set.
    /// ```
    /// assert_eq!(syrp_drawable::DrawableComposite::new().bounding_box(), None);
    /// ```
    #[doc(alias = "getBoundingBox")]
    pub fn bounding_box(&self) -> Option<Parallelogram<f32>> {
        self.bounding_box
    }

    /// Moves the content area onto `target`, a parallelogram or a `Rect`; `None` goes back to
    /// the children's own coordinates. It has no effect without a content area of some size.
    /// ```
    /// use syrp_geom::{Parallelogram, Rect};
    /// let mut group = syrp_drawable::DrawableComposite::new();
    /// group.set_bounding_box(Some(Parallelogram::from(Rect::new(0.0, 0.0, 5.0, 5.0))));
    /// assert_eq!(group.bounding_box().unwrap().width(), 5.0);
    /// ```
    #[doc(alias = "setBoundingBox")]
    #[doc(alias = "resetBoundingBoxToContentArea")]
    pub fn set_bounding_box(&mut self, target: Option<Parallelogram<f32>>) {
        self.bounding_box = target;
    }

    /// The same group with [this bounding box](DrawableComposite::set_bounding_box).
    /// ```
    /// use syrp_geom::Rect;
    /// let area = Rect::new(0.0, 0.0, 5.0, 5.0);
    /// let group = syrp_drawable::DrawableComposite::new().with_bounding_box(area);
    /// assert_eq!(group.bounding_box(), Some(area.into()));
    /// ```
    #[must_use]
    pub fn with_bounding_box(mut self, target: impl Into<Parallelogram<f32>>) -> Self {
        self.bounding_box = Some(target.into());
        self
    }

    /// The transform from the children's coordinates to the group's.
    pub(crate) fn placement(&self) -> AffineTransform {
        match (self.content_area, &self.bounding_box) {
            (Some(content), Some(target)) => onto(content, target),
            _ => AffineTransform::IDENTITY,
        }
    }

    fn draw(&self, g: &mut Graphics<'_>, opacity: f32) -> Result<(), DrawableError> {
        if self.children.is_empty() {
            return Ok(());
        }
        let layer = opacity < 1.0;
        if layer {
            g.begin_transparency_layer(opacity);
        }
        let placement = self.placement();
        let mut result = Ok(());
        for child in &self.children {
            result = result.and(child.draw(g, &placement, 1.0));
        }
        if layer {
            // The layer begun above is the last state saved.
            let _ = g.end_transparency_layer();
        }
        result
    }
}
