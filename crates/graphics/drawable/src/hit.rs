// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Asking a tree what is where: hit testing and finding by name.

use syrp_geom::{AffineTransform, Point};
use syrp_gfx::{PathQuery, TOLERANCE_FOR_TESTING};
use syrp_gfx_api::Path;

use crate::Drawable;
use crate::shape::{ShapeStyle, scaled_tolerance};
use crate::tree::Node;

impl Drawable {
    /// Whether `point` is on something the drawable paints. It is in the coordinates that
    /// [`bounds`](Drawable::bounds) uses, so the drawable's transform is taken into account.
    ///
    /// A shape is hit on its fill or its stroke, unless that is fully transparent; dashes have
    /// gaps. An image is hit anywhere in its box, whatever its pixels. A composite is hit where
    /// any of its children is; they are tried from front to back. Nothing outside a clip path is
    /// hit. The opacity of the drawables makes no difference.
    /// ```
    /// use syrp_drawable::{Drawable, DrawableRectangle};
    /// use syrp_geom::{AffineTransform, Point, Rect};
    /// let button = Drawable::from(DrawableRectangle::new(Rect::new(0.0, 0.0, 10.0, 10.0)))
    ///     .with_transform(AffineTransform::translation(50.0, 0.0));
    /// assert!(button.hit_test(Point::new(55.0, 5.0)));
    /// assert!(!button.hit_test(Point::new(5.0, 5.0)));
    /// ```
    #[doc(alias = "hitTest")]
    pub fn hit_test(&self, point: Point<f32>) -> bool {
        self.hit(point.cast(), &AffineTransform::IDENTITY)
    }

    fn hit(&self, point: Point<f64>, outer: &AffineTransform) -> bool {
        let transform = self.transform().followed_by(outer);
        // A flattened drawable has no area to hit.
        let Some(back) = transform.inverted() else {
            return false;
        };
        let local: Point<f32> = back.transform_point(point).cast();
        let tolerance = scaled_tolerance(TOLERANCE_FOR_TESTING, &transform);
        if let Some(clip) = self.clip_path()
            && !clip.contains(local, tolerance)
        {
            return false;
        }
        let on_shape = |style: &ShapeStyle, path: &Path| {
            let filled = !style.fill().is_invisible() && path.contains(local, tolerance);
            let stroke = || style.stroke_outline(path, &transform);
            filled || stroke().is_some_and(|outline| outline.contains(local, tolerance))
        };
        match self.node() {
            Node::Composite(composite) => {
                let transform = composite.placement().followed_by(&transform);
                let mut front_to_back = composite.children().iter().rev();
                front_to_back.any(|child| child.hit(point, &transform))
            }
            Node::Path(shape) => on_shape(shape.style(), shape.path()),
            Node::Rectangle(shape) => on_shape(shape.style(), &shape.to_path()),
            Node::Image(image) => image.outline().contains(local, tolerance),
        }
    }

    /// The first drawable called `name`, in the order they are drawn: this one, then its
    /// children, each followed by its own.
    /// ```
    /// use syrp_drawable::{Drawable, DrawableComposite, DrawablePath};
    /// let needle = Drawable::from(DrawablePath::default()).with_name("needle");
    /// let dial = Drawable::from(DrawableComposite::new().with_child(needle));
    /// assert!(dial.find_by_name("needle").is_some());
    /// assert!(dial.find_by_name("knob").is_none());
    /// ```
    pub fn find_by_name(&self, name: &str) -> Option<&Drawable> {
        if self.name() == Some(name) {
            return Some(self);
        }
        let children = self.as_composite()?.children();
        children.iter().find_map(|child| child.find_by_name(name))
    }

    /// The first drawable called `name`, to change, such as the needle of a dial to turn.
    /// ```
    /// use syrp_drawable::{Drawable, DrawableComposite, DrawablePath};
    /// use syrp_geom::AffineTransform;
    /// let needle = Drawable::from(DrawablePath::default()).with_name("needle");
    /// let mut dial = Drawable::from(DrawableComposite::new().with_child(needle));
    /// let needle = dial.find_by_name_mut("needle").unwrap();
    /// needle.set_transform(AffineTransform::rotation(0.5));
    /// ```
    pub fn find_by_name_mut(&mut self, name: &str) -> Option<&mut Drawable> {
        if self.name() == Some(name) {
            return Some(self);
        }
        let children = self.as_composite_mut()?.children_mut();
        children.iter_mut().find_map(|c| c.find_by_name_mut(name))
    }
}
