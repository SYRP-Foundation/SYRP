// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3: hit testing and finding by name.

mod common;

use common::{rect, rect_path, solid};
use syrp_drawable::{
    Drawable, DrawableComposite, DrawableImage, DrawablePath, DrawableRectangle, ShapeStyle,
};
use syrp_geom::{AffineTransform, Point};
use syrp_gfx::{PathExt, colours};
use syrp_gfx_api::{Colour, FillRule, Stroke};
use syrp_image::{Image, PixelFormat};

fn p(x: f32, y: f32) -> Point<f32> {
    Point::new(x, y)
}

fn square() -> Drawable {
    DrawableRectangle::new(rect(0.0, 0.0, 10.0, 10.0)).into()
}

#[test]
fn b3_a_path_is_hit_on_its_fill_or_its_stroke() {
    let mut ring = rect_path(0.0, 0.0, 20.0, 20.0);
    ring.add_rectangle(rect(5.0, 5.0, 10.0, 10.0));
    ring.set_fill_rule(FillRule::EvenOdd);
    let shape = Drawable::from(DrawablePath::new(ring.clone()));
    assert!(shape.hit_test(p(2.0, 2.0)));
    assert!(!shape.hit_test(p(10.0, 10.0)), "in the hole");
    assert!(!shape.hit_test(p(-1.0, 10.0)));
    let style = ShapeStyle::default().with_stroke(Stroke::new(4.0), solid(colours::RED));
    let stroked = Drawable::from(DrawablePath::new(ring).with_style(style));
    assert!(stroked.hit_test(p(-1.0, 10.0)));
    assert!(stroked.hit_test(p(6.0, 10.0)));
    assert!(!stroked.hit_test(p(10.0, 10.0)));
}

#[test]
fn b3_transparent_paint_and_dash_gaps_are_not_hit() {
    let clear = ShapeStyle::filled(solid(Colour::TRANSPARENT));
    let dashes = Stroke::new(2.0).with_dashes([2.0, 2.0], 0.0);
    let style = clear.with_stroke(dashes, solid(colours::RED));
    let shape = DrawablePath::new(rect_path(0.0, 0.0, 10.0, 10.0)).with_style(style);
    let shape = Drawable::from(shape);
    assert!(!shape.hit_test(p(5.0, 5.0)));
    assert!(shape.hit_test(p(1.0, 0.5)));
    assert!(!shape.hit_test(p(3.0, 0.5)));
}

#[test]
fn b3_transforms_and_clips_apply() {
    let shape = square()
        .with_clip_path(rect_path(0.0, 0.0, 5.0, 10.0))
        .with_transform(AffineTransform::scale(10.0, 1.0));
    assert!(shape.hit_test(p(45.0, 5.0)));
    assert!(!shape.hit_test(p(55.0, 5.0)), "outside the clip");
    let flat = square().with_transform(AffineTransform::scale(1.0, 0.0));
    assert!(!flat.hit_test(p(5.0, 0.0)));
}

#[test]
fn b3_images_and_composites() {
    let image = Image::new(PixelFormat::Argb, 4, 4, true).unwrap();
    let image = DrawableImage::new(image).with_bounding_box(rect(20.0, 0.0, 10.0, 10.0));
    let group = DrawableComposite::new()
        .with_child(square())
        .with_child(image)
        .with_content_area(rect(0.0, 0.0, 30.0, 10.0))
        .with_bounding_box(rect(0.0, 0.0, 60.0, 20.0));
    let group = Drawable::from(group);
    assert!(group.hit_test(p(15.0, 15.0)));
    assert!(!group.hit_test(p(30.0, 10.0)), "between the children");
    assert!(group.hit_test(p(50.0, 10.0)), "transparent pixels count");
    assert!(!Drawable::from(DrawableImage::new(Image::null())).hit_test(p(0.0, 0.0)));
    assert!(!Drawable::from(DrawableComposite::new()).hit_test(p(0.0, 0.0)));
}

#[test]
fn b3_find_by_name_goes_in_draw_order() {
    let inner = DrawableComposite::new().with_child(square().with_name("a").with_opacity(0.1));
    let mut tree = Drawable::from(
        DrawableComposite::new()
            .with_child(inner)
            .with_child(square().with_name("a").with_opacity(0.2))
            .with_child(square().with_name("b")),
    )
    .with_name("root");
    assert_eq!(tree.find_by_name("a").unwrap().opacity(), 0.1);
    assert!(tree.find_by_name("root").unwrap().as_composite().is_some());
    assert!(tree.find_by_name("").is_none());
    tree.find_by_name_mut("b").unwrap().set_opacity(0.5);
    assert_eq!(tree.find_by_name("b").unwrap().opacity(), 0.5);
}
