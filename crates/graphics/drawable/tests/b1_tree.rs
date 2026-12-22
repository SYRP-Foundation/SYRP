// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1: the tree, its drawing order, bounds, names and copies.

mod common;

use common::{ID, draw_log, log, record, rect, rect_path, solid};
use syrp_drawable::{Drawable, DrawableComposite, DrawableError, DrawablePath, ShapeStyle};
use syrp_error::Diagnostic;
use syrp_geom::{AffineTransform, Rect};
use syrp_gfx::{FillType, Graphics, colours};
use syrp_gfx_api::{Colour, DisplayList, ImageHandle, Path, Stroke};

fn square(at: f32, colour: Colour) -> DrawablePath {
    DrawablePath::new(rect_path(at, at, 10.0, 10.0)).with_style(ShapeStyle::filled(solid(colour)))
}

#[test]
fn b1_children_are_drawn_in_order() {
    let group = DrawableComposite::new()
        .with_child(square(0.0, colours::RED))
        .with_child(DrawableComposite::new().with_child(square(5.0, colours::LIME)))
        .with_child(square(9.0, colours::BLUE));
    let expected = [
        "fill 0,0 10x10 ffff0000",
        "fill 5,5 10x10 ff00ff00",
        "fill 9,9 10x10 ff0000ff",
    ];
    assert_eq!(draw_log(&group.into()), expected);
}

#[test]
fn b1_own_transform_comes_before_the_one_passed_in() {
    let shape = Drawable::from(square(0.0, colours::RED))
        .with_transform(AffineTransform::translation(3.0, 0.0));
    let list = record(&shape, &AffineTransform::scale(2.0, 2.0), 1.0);
    let expected = ["transform +6,0 x2,2", "fill 0,0 10x10 ffff0000", "pop"];
    assert_eq!(log(&list), expected);
    // A parent's transform works like the one passed in.
    let parent = Drawable::from(DrawableComposite::new().with_child(shape))
        .with_transform(AffineTransform::scale(2.0, 2.0));
    assert_eq!(parent.bounds(), Some(rect(6.0, 0.0, 20.0, 20.0)));
}

#[test]
fn b1_composite_opacity_is_one_layer() {
    let group = DrawableComposite::new()
        .with_child(square(0.0, colours::RED))
        .with_child(square(5.0, colours::RED));
    let faded = Drawable::from(group).with_opacity(0.5);
    let expected = [
        "layer 0.25",
        "fill 0,0 10x10 ffff0000",
        "fill 5,5 10x10 ffff0000",
        "pop",
    ];
    assert_eq!(log(&record(&faded, &ID, 0.5)), expected);
}

#[test]
fn b1_nothing_is_recorded_at_opacity_zero_or_nan() {
    let shape = Drawable::from(square(0.0, colours::RED));
    assert!(record(&shape, &ID, 0.0).is_empty());
    assert!(record(&shape, &ID, f32::NAN).is_empty());
    assert!(record(&shape.with_opacity(-1.0), &ID, 1.0).is_empty());
}

#[test]
fn b1_bounds_include_strokes_and_scale_them() {
    let style = ShapeStyle::default().with_stroke(Stroke::new(2.0), solid(colours::RED));
    let shape = DrawablePath::new(rect_path(0.0, 0.0, 10.0, 10.0)).with_style(style.clone());
    let mut shape = Drawable::from(shape);
    assert_eq!(shape.bounds(), Some(rect(-1.0, -1.0, 12.0, 12.0)));
    shape.set_transform(AffineTransform::scale(3.0, 1.0));
    assert_eq!(shape.bounds(), Some(rect(-3.0, -1.0, 36.0, 12.0)));
    // Strokes that draw nothing do not count.
    for (width, colour) in [(0.0, colours::RED), (2.0, Colour::TRANSPARENT)] {
        let stroke = Some((Stroke::new(width), solid(colour)));
        shape.as_path_mut().unwrap().style_mut().set_stroke(stroke);
        assert_eq!(shape.bounds(), Some(rect(0.0, 0.0, 30.0, 10.0)));
    }
}

#[test]
fn b1_bounds_are_tight_after_a_rotation() {
    let mut circle = Path::new();
    syrp_gfx::PathExt::add_ellipse(&mut circle, rect(-5.0, -5.0, 10.0, 10.0));
    let turned = Drawable::from(DrawablePath::new(circle))
        .with_transform(AffineTransform::rotation(std::f64::consts::FRAC_PI_4));
    let bounds = turned.bounds().unwrap();
    // The box of the rotated box would be 14.1 wide.
    assert!((bounds.width() - 10.0).abs() < 0.01, "{bounds:?}");
}

#[test]
fn b1_a_line_without_height_still_has_bounds() {
    let mut line = Path::new();
    line.move_to(1.0, 2.0);
    line.line_to(9.0, 2.0);
    let group = DrawableComposite::new().with_child(DrawablePath::new(line));
    assert_eq!(
        Drawable::from(group).bounds(),
        Some(rect(1.0, 2.0, 8.0, 0.0))
    );
}

#[test]
fn b1_clone_is_deep() {
    let original = Drawable::from(DrawableComposite::new().with_child(square(0.0, colours::RED)));
    let mut copy = original.clone().with_name("copy");
    copy.as_composite_mut().unwrap().children_mut()[0].set_opacity(0.0);
    assert_eq!(original.name(), None);
    assert_eq!(
        original.as_composite().unwrap().children()[0].opacity(),
        1.0
    );
}

#[test]
fn b1_an_unusable_tile_is_reported_and_the_rest_is_drawn() {
    let tile = FillType::from_tiled_image(ImageHandle::from_raw(1), ID);
    let bad = DrawablePath::new(rect_path(0.0, 0.0, 9.0, 9.0)).with_style(ShapeStyle::filled(tile));
    let group = DrawableComposite::new()
        .with_child(bad)
        .with_child(square(0.0, colours::RED));
    let mut list = DisplayList::new();
    let mut g = Graphics::new(&mut list, Rect::new(0, 0, 99, 99));
    let error = Drawable::from(group).draw(&mut g, &ID, 1.0).unwrap_err();
    drop(g);
    assert_eq!(error, DrawableError::UnusableTile);
    assert_eq!(log(&list), ["fill 0,0 10x10 ffff0000"]);
}

#[test]
fn b1_error_codes_are_catalogued() {
    let catalogue = include_str!("../../../../errors/drawable.toml");
    let code = DrawableError::UnusableTile.code();
    assert!(catalogue.contains(code.as_str()));
    assert!(!DrawableError::UnusableTile.to_string().is_empty());
}
