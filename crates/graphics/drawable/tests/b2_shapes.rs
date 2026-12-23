// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2: how each kind is painted.

mod common;

use common::{ID, draw_log, log, record, rect, rect_path, solid};
use syrp_drawable::{
    Drawable, DrawableComposite, DrawableImage, DrawablePath, DrawableRectangle, ShapeStyle,
};
use syrp_geom::{Parallelogram, Point};
use syrp_gfx::{ColourExt, ColourGradient, FillType, PathQuery, colours};
use syrp_gfx_api::{Colour, ImageHandle, Op, RenderTarget, Renderer, ResamplingQuality, Stroke};
use syrp_image::{Image, ImageRegistry, PixelFormat};
use syrp_render_cpu::CpuRenderer;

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

fn rectangle(corner: f32) -> DrawableRectangle {
    DrawableRectangle::new(rect(1.0, 2.0, 20.0, 10.0)).with_corner_size(Point::new(corner, corner))
}

#[test]
fn b2_a_rectangle_has_square_or_rounded_corners() {
    let near_corner = Point::new(1.3, 2.3);
    assert!(rectangle(0.0).to_path().contains(near_corner, 0.1));
    let rounded = rectangle(4.0).to_path();
    assert!(!rounded.contains(near_corner, 0.1));
    assert_eq!(rounded.tight_bounds(), Some(rect(1.0, 2.0, 20.0, 10.0)));
    // Too large a corner stops at half the side.
    assert_eq!(
        rectangle(99.0).to_path().tight_bounds(),
        rounded.tight_bounds()
    );
    let expected = ["fill 1,2 20x10 ff000000"];
    assert_eq!(draw_log(&rectangle(0.0).into()), expected);
}

#[test]
fn b2_corners_follow_a_slanted_rectangle() {
    let corners = [(10.0, 0.0), (30.0, 0.0), (0.0, 20.0)].map(|(x, y)| Point::new(x, y));
    let slanted = Parallelogram::new(corners[0], corners[1], corners[2]);
    let sharp = DrawableRectangle::new(slanted);
    let round = sharp.clone().with_corner_size(Point::new(3.0, 3.0));
    let near_corner = Point::new(29.0, 0.5);
    assert!(sharp.to_path().contains(near_corner, 0.01));
    assert!(!round.to_path().contains(near_corner, 0.01));
    let middle = Point::new(15.0, 10.0);
    assert!(round.to_path().contains(middle, 0.01));
}

fn dot() -> Image {
    let mut image = Image::new(PixelFormat::Argb, 2, 1, true).unwrap();
    image.set_pixel_at(0, 0, colours::RED);
    image
}

#[test]
fn b2_an_image_uses_the_handle_its_registry_gives() {
    let image = dot();
    let registry = ImageRegistry::new();
    let drawable = Drawable::from(DrawableImage::new(image.clone()));
    assert_eq!(drawable.bounds(), Some(rect(0.0, 0.0, 2.0, 1.0)));
    drawable.register_images(&registry);
    let handle = registry.handle_for(&image).unwrap();
    assert_eq!(
        draw_log(&drawable),
        [format!("image #{} 2x1", handle.raw())]
    );
    assert!(registry.resolve(handle).is_some());
    assert!(draw_log(&DrawableImage::new(Image::null()).into()).is_empty());
}

#[test]
fn b2_an_image_is_stretched_onto_its_parallelogram() {
    let mirrored = [(10.0, 0.0), (6.0, 0.0), (10.0, 5.0)].map(|(x, y)| Point::new(x, y));
    let target = Parallelogram::new(mirrored[0], mirrored[1], mirrored[2]);
    let drawable = Drawable::from(DrawableImage::new(dot()).with_bounding_box(target));
    assert_eq!(draw_log(&drawable)[0], "transform +10,0 x-2,5");
    assert_eq!(drawable.bounds(), Some(rect(6.0, 0.0, 4.0, 5.0)));
}

#[test]
fn b2_an_overlay_is_masked_by_the_image_and_fades_with_it() {
    let shade = colours::BLACK.with_alpha(0.5);
    let image = DrawableImage::new(dot()).with_overlay_colour(shade);
    let id = image.image().data_id().unwrap();
    let mut expected = vec![
        format!("image #{id} 2x1"),
        format!("mask #{id}"),
        "rect 0,0 2x1 80000000".into(),
        "pop".into(),
    ];
    assert_eq!(draw_log(&image.clone().into()), expected);
    expected.insert(0, "layer 0.25".into());
    expected.push("pop".into());
    let faded = Drawable::from(image.with_opacity(0.5));
    assert_eq!(log(&record(&faded, &ID, 0.5)), expected);
}

/// Draws into 4 by 4 pixels over transparent black.
fn render(drawable: &Drawable) -> Vec<[u8; 4]> {
    let mut renderer = CpuRenderer::new();
    for image in drawable.images() {
        let handle = ImageHandle::from_raw(image.data_id().unwrap());
        let rgba: Vec<u8> = (0..image.height() as i32)
            .flat_map(|y| (0..image.width() as i32).map(move |x| (x, y)))
            .flat_map(|(x, y)| image.pixel_at(x, y).to_rgba())
            .collect();
        // Opaque and fully transparent pixels are the same when premultiplied.
        let (w, h) = (image.width(), image.height());
        renderer.images_mut().insert(handle, w, h, &rgba).unwrap();
    }
    let mut target = RenderTarget::with_pixels(4, 4, 1.0).unwrap();
    let list = record(drawable, &ID, 1.0);
    renderer.render(&list, &mut target).unwrap();
    let pixels = target.pixels().unwrap().chunks_exact(4);
    pixels.map(|p| p.try_into().unwrap()).collect()
}

#[test]
fn b2_pixels_of_every_kind_through_the_cpu_renderer() {
    let red = ShapeStyle::filled(solid(colours::RED));
    let shade = colours::BLUE;
    let picture = DrawableComposite::new()
        .with_child(DrawableRectangle::new(rect(0.0, 0.0, 2.0, 2.0)).with_style(red))
        .with_child(DrawablePath::new(rect_path(2.0, 0.0, 2.0, 2.0)))
        .with_child(
            DrawableImage::new(dot())
                .with_bounding_box(rect(0.0, 2.0, 4.0, 2.0))
                .with_resampling_quality(ResamplingQuality::Low)
                .with_overlay_colour(shade),
        );
    let pixels = render(&picture.into());
    assert_eq!(pixels[0], [255, 0, 0, 255]); // the rectangle
    assert_eq!(pixels[3], [0, 0, 0, 255]); // the path
    assert_eq!(pixels[12], [0, 0, 255, 255]); // the overlay, where the image is opaque
    assert_eq!(pixels[15], [0, 0, 0, 0]); // and not where it is transparent
}

#[test]
fn b2_a_half_transparent_shape_does_not_show_its_fill_through_the_stroke() {
    let shape = path_with(style().with_stroke(Stroke::new(8.0), solid(colours::BLUE)));
    let pixels = render(&shape.with_opacity(0.5));
    assert_eq!(pixels[0][0], 0, "no red under the stroke: {:?}", pixels[0]);
}
