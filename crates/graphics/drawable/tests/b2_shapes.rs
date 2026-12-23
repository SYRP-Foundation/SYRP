// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2: how each kind is painted.

mod common;

use common::{ID, draw_log, log, record, rect_path, solid};
use syrp_drawable::{Drawable, DrawablePath, ShapeStyle};
use syrp_gfx::{ColourGradient, FillType, colours};
use syrp_gfx_api::{Colour, Op, Stroke};

fn style() -> ShapeStyle {
    ShapeStyle::filled(solid(colours::RED)).with_stroke(Stroke::new(2.0), solid(colours::BLUE))
}

fn path_with(style: ShapeStyle) -> Drawable {
    DrawablePath::new(rect_path(0.0, 0.0, 10.0, 10.0))
        .with_style(style)
        .into()
}

#[test]
fn b2_the_stroke_is_drawn_over_the_fill() {
    let expected = ["fill 0,0 10x10 ffff0000", "stroke 0,0 10x10 w2 ff0000ff"];
    assert_eq!(draw_log(&path_with(style())), expected);
}

#[test]
fn b2_opacity_needs_a_layer_only_for_fill_and_stroke_together() {
    let both = log(&record(&path_with(style()), &ID, 0.5));
    assert_eq!((both[0].as_str(), both.len()), ("layer 0.5", 4));
    let fill = path_with(ShapeStyle::filled(solid(colours::RED).with_opacity(0.5)));
    assert_eq!(log(&record(&fill, &ID, 0.5)), ["fill 0,0 10x10 40ff0000"]);
}

#[test]
fn b2_invisible_paint_is_left_out() {
    let clear = ShapeStyle::filled(solid(Colour::TRANSPARENT));
    assert!(draw_log(&path_with(clear.clone())).is_empty());
    let outline = clear.with_stroke(Stroke::new(1.0), solid(colours::RED));
    assert_eq!(
        draw_log(&path_with(outline)),
        ["stroke 0,0 10x10 w1 ffff0000"]
    );
    let thin = ShapeStyle::default().with_stroke(Stroke::new(0.0), solid(colours::RED));
    assert_eq!(draw_log(&path_with(thin)), ["fill 0,0 10x10 ff000000"]);
}

#[test]
fn b2_dashes_and_gradients_reach_the_list() {
    let gradient = ColourGradient::vertical(colours::RED, 0.0, colours::BLUE, 10.0);
    let stroke = Stroke::new(1.0).with_dashes([3.0, 1.0], 0.5);
    let style = ShapeStyle::filled(FillType::from_gradient(gradient))
        .with_stroke(stroke, solid(colours::BLACK));
    let list = record(&path_with(style), &ID, 1.0);
    assert_eq!(log(&list)[0], "fill 0,0 10x10 gradient");
    let Some(Op::StrokePath { stroke, .. }) = list.get(1) else {
        panic!("no stroke");
    };
    assert_eq!(
        (stroke.dashes(), stroke.dash_offset()),
        (&[3.0, 1.0][..], 0.5)
    );
}
