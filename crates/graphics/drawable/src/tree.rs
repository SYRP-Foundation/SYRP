// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`Drawable`], the node of the tree, and [`DrawableComposite`], the kind that has children.

use syrp_geom::{AffineTransform, Rect};
use syrp_gfx::Graphics;

use crate::extent::Extent;
use crate::{DrawableError, DrawablePath};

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
}

#[derive(Clone, Debug)]
enum Node {
    Composite(DrawableComposite),
    Path(Box<DrawablePath>),
}

/// A picture, or a part of one: a composite or a path, with a name, a transform and
/// an opacity.
///
/// Make one from either kind with `from`. A clone is deep: changing it leaves the original as
/// it was.
///
/// Coordinates go through the node's own [transform](Drawable::transform) first, then through
/// that of the composite it is in.
///
/// Drawing, measuring and dropping a tree recurse into it, so do not nest thousands of
/// composites.
/// ```
/// use syrp_drawable::{Drawable, DrawablePath};
/// use syrp_geom::{AffineTransform, Rect};
/// use syrp_gfx::PathExt;
/// let mut path = syrp_gfx_api::Path::new();
/// path.add_rectangle(Rect::new(0.0, 0.0, 2.0, 2.0));
/// let square = Drawable::from(DrawablePath::new(path))
///     .with_transform(AffineTransform::scale(5.0, 5.0));
/// assert_eq!(square.bounds(), Some(Rect::new(0.0, 0.0, 10.0, 10.0)));
/// ```
#[derive(Clone, Debug)]
pub struct Drawable {
    name: Option<String>,
    transform: AffineTransform,
    opacity: f32,
    node: Node,
}

impl Drawable {
    fn new(node: Node) -> Self {
        Self {
            name: None,
            transform: AffineTransform::IDENTITY,
            opacity: 1.0,
            node,
        }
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

    /// Draws the tree. Everything is moved by `transform`, after the drawable's own, and faded
    /// by `opacity` (0 to 1) on top of its own. The state of `g` is the same afterwards.
    ///
    /// # Errors
    /// [`DrawableError::UnusableTile`] if a fill or stroke with a tiled image had to be left
    /// out. Everything else is drawn all the same.
    /// ```
    /// use syrp_drawable::{Drawable, DrawablePath};
    /// use syrp_geom::{AffineTransform, Rect};
    /// use syrp_gfx::PathExt;
    /// let mut path = syrp_gfx_api::Path::new();
    /// path.add_rectangle(Rect::new(0.0, 0.0, 9.0, 9.0));
    /// let square = Drawable::from(DrawablePath::new(path));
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
        if g.is_clip_empty() {
            return Ok(());
        }
        match &self.node {
            Node::Composite(composite) => composite.draw(&mut g, opacity),
            Node::Path(shape) => shape.style().draw(shape.path(), &mut g, opacity),
        }
    }

    /// The box around everything that is drawn, strokes included, after the drawable's
    /// transform; `None` if there is nothing. A path counts even where its fill is transparent, but an invisible stroke does not.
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
        match &self.node {
            Node::Composite(composite) => {
                let mut all = Extent::default();
                for child in &composite.children {
                    all.add(child.extent(&transform));
                }
                all
            }
            Node::Path(shape) => shape.style().extent(shape.path(), &transform),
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

/// A group of drawables, drawn in order: the first at the back.
/// ```
/// use syrp_drawable::{Drawable, DrawableComposite, DrawablePath};
/// let group = DrawableComposite::new().with_child(DrawablePath::default());
/// assert_eq!(Drawable::from(group).bounds(), None);
/// ```
#[derive(Clone, Debug, Default)]
pub struct DrawableComposite {
    children: Vec<Drawable>,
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

    fn draw(&self, g: &mut Graphics<'_>, opacity: f32) -> Result<(), DrawableError> {
        if self.children.is_empty() {
            return Ok(());
        }
        let layer = opacity < 1.0;
        if layer {
            g.begin_transparency_layer(opacity);
        }
        let mut result = Ok(());
        for child in &self.children {
            result = result.and(child.draw(g, &AffineTransform::IDENTITY, 1.0));
        }
        if layer {
            // The layer begun above is the last state saved.
            let _ = g.end_transparency_layer();
        }
        result
    }
}
