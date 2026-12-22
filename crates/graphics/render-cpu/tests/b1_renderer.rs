// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1: targets, scale, drawing over, modes and errors.

mod common;

use common::{BLUE, GREEN, RED, draw, px};
use syrp_error::Diagnostic;
use syrp_geom::Rect;
use syrp_gfx_api::{
    BlendMode, Brush, Colour, DisplayList, FontHandle, Glyph, GradientStop, ImageHandle, Path,
    RenderError, RenderTarget, Renderer, ResamplingQuality,
};
use syrp_render_cpu::{CpuRenderError, CpuRenderer, RenderMode};

fn full(colour: Colour) -> DisplayList {
    let mut list = DisplayList::new();
    list.fill_rect(Rect::new(0, 0, 1000, 1000), colour);
    list
}

#[test]
fn b1_a_target_without_pixels_is_invalid() {
    let mut surface = RenderTarget::new(4, 4, 1.0).unwrap();
    let result = CpuRenderer::new().render(&full(RED), &mut surface);
    assert_eq!(result, Err(RenderError::InvalidTarget));
}

#[test]
fn b1_the_target_scale_is_the_root_transform() {
    let mut list = DisplayList::new();
    list.fill_rect(Rect::new(2, 2, 4, 4), RED);
    let mut target = RenderTarget::from_logical(8.0, 8.0, 2.0, true).unwrap();
    CpuRenderer::new().render(&list, &mut target).unwrap();
    for (x, y, inside) in [(3, 4, false), (4, 4, true), (11, 11, true), (12, 11, false)] {
        assert_eq!(px(&target, x, y)[3] == 255, inside, "({x}, {y})");
    }
}

#[test]
fn b1_pixels_are_premultiplied_rgba_rows_from_the_top() {
    let target = draw(2, 2, |l| {
        l.fill_rect(Rect::new(1, 0, 1, 1), Colour::from_rgba(255, 0, 0, 128));
        l.fill_rect(Rect::new(0, 1, 1, 1), Colour::from_rgba(1, 2, 3, 255));
    });
    let want = [0, 0, 0, 0, 128, 0, 0, 128, 1, 2, 3, 255, 0, 0, 0, 0];
    assert_eq!(target.pixels().unwrap(), want);
}

#[test]
fn b1_a_render_draws_over_the_existing_contents() {
    let mut target = RenderTarget::with_pixels(2, 1, 1.0).unwrap();
    let mut renderer = CpuRenderer::new();
    renderer.render(&full(BLUE), &mut target).unwrap();
    let mut half = DisplayList::new();
    half.fill_rect(Rect::new(0, 0, 1, 1), Colour::from_rgba(255, 0, 0, 128));
    renderer.render(&half, &mut target).unwrap();
    let [r, g, b, a] = px(&target, 0, 0);
    assert!(r.abs_diff(128) <= 1 && g == 0 && b.abs_diff(127) <= 1 && a == 255);
    assert_eq!(px(&target, 1, 0), [0, 0, 255, 255], "untouched");
}

#[test]
fn b1_blend_modes_ignore_earlier_contents_syrp_choice() {
    let mut target = RenderTarget::with_pixels(1, 1, 1.0).unwrap();
    let mut renderer = CpuRenderer::new();
    renderer.render(&full(BLUE), &mut target).unwrap();
    let mut list = DisplayList::new();
    list.push_layer(1.0, BlendMode::Multiply);
    list.fill_rect(Rect::new(0, 0, 1, 1), RED);
    renderer.render(&list, &mut target).unwrap();
    assert_eq!(
        px(&target, 0, 0),
        [255, 0, 0, 255],
        "red, not red times blue"
    );
}

#[test]
fn b1_a_failed_render_changes_nothing_and_the_renderer_still_works() {
    let font = FontHandle::from_raw(9);
    let image = ImageHandle::from_raw(7);
    let mut renderer = CpuRenderer::new();
    let mut target = RenderTarget::with_pixels(2, 2, 1.0).unwrap();
    let mut list = full(RED);
    list.push_layer(0.5, BlendMode::Normal);
    list.push_clip_rect(Rect::new(0, 0, 1, 1));
    let mut glyphs = list.clone();
    glyphs.draw_glyphs(font, 10.0, &[Glyph::new(0, Default::default())], RED);
    list.draw_image(
        image,
        Rect::new(0, 0, 2, 2),
        Default::default(),
        ResamplingQuality::Low,
    );
    let unknown = renderer.render(&list, &mut target);
    assert_eq!(unknown, Err(RenderError::UnknownImage(image)));
    let unknown = renderer.render(&glyphs, &mut target);
    assert_eq!(unknown, Err(RenderError::UnknownFont(font)));
    assert!(target.pixels().unwrap().iter().all(|&b| b == 0));
    renderer.render(&full(GREEN), &mut target).unwrap();
    assert_eq!(px(&target, 1, 1), [0, 255, 0, 255]);
}

#[test]
fn b1_too_large_targets_are_a_coded_backend_error() {
    let mut target = RenderTarget::with_pixels(65_409, 1, 1.0).unwrap();
    let mut renderer = CpuRenderer::new();
    let error = renderer
        .render_with_stats(&full(RED), &mut target)
        .unwrap_err();
    assert!(matches!(error, CpuRenderError::TargetTooLarge { .. }));
    assert_eq!(error.code().as_str(), "SYRP-GFX-0200");
    let Err(RenderError::Backend(text)) = renderer.render(&full(RED), &mut target) else {
        panic!("the trait reports a backend error");
    };
    assert!(text.starts_with("SYRP-GFX-0200: ") && text.contains("65409 x 1"));
}

#[test]
fn b1_the_error_code_is_in_the_catalogue() {
    let catalogue = include_str!("../../../../errors/gfx.toml");
    assert!(catalogue.contains("code = \"SYRP-GFX-0200\""));
}

#[test]
fn b1_the_longest_side_and_empty_targets_render() {
    let mut renderer = CpuRenderer::new();
    for (w, h) in [(65_408, 1), (1, 65_408), (0, 5), (5, 0), (0, 0), (3, 3)] {
        let mut target = RenderTarget::with_pixels(w, h, 100.0).unwrap();
        renderer.render(&full(RED), &mut target).unwrap();
        let pixels = target.pixels().unwrap();
        assert!(
            pixels.chunks_exact(4).all(|p| p == [255, 0, 0, 255]),
            "{w} x {h}"
        );
    }
}

#[test]
fn b1_fast_mode_matches_deterministic_mode_within_rounding() {
    let mut list = DisplayList::new();
    let stops = [GradientStop::new(0.0, RED), GradientStop::new(1.0, BLUE)];
    let ramp = Brush::linear(Default::default(), syrp_geom::Point::new(90.0, 60.0), stops);
    for i in 0..60 {
        let i = i as f32;
        let mut p = Path::new();
        p.move_to(i, 2.0 * i);
        p.cubic_to(90.0, i, 3.0 * i, 80.0, 100.0 - i, 90.0);
        p.close();
        list.push_layer(0.7, BlendMode::Screen);
        list.push_clip_rect(Rect::new(i / 2.0, 5.25, 70.0, 80.0));
        list.fill_path(&p, &ramp);
        list.pop_all();
    }
    let mut reference = RenderTarget::with_pixels(100, 100, 1.0).unwrap();
    CpuRenderer::new().render(&list, &mut reference).unwrap();
    for threads in [0, 1, 3, u16::MAX] {
        let mut renderer = CpuRenderer::with_mode(RenderMode::fast(threads));
        // Twice, since the second render reuses the workers; and once at another size between.
        for size in [100, 40, 100] {
            let mut target = RenderTarget::with_pixels(size, size, 1.0).unwrap();
            renderer.render(&list, &mut target).unwrap();
            for y in 0..size {
                for x in 0..size {
                    common::near(&target, x, y, px(&reference, x, y), 3);
                }
            }
        }
    }
}
