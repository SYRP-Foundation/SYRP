// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B4: glyph runs, drawn from a synthetic outline font.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{BLUE, GREEN, RED, area, near, poly, px};
use syrp_geom::{AffineTransform, Point, Rect};
use syrp_gfx_api::{
    Brush, Colour, DisplayList, FontHandle, Glyph, GradientStop, Path, RenderError, RenderTarget,
    Renderer,
};
use syrp_render_cpu::{CpuRenderer, GlyphOutlines};

const FONT: FontHandle = FontHandle::from_raw(3);

/// Glyph 0 is blank, any other is a box `id` tenths of an em wide and half an em tall, standing
/// on the baseline. Counts how often it is asked.
#[derive(Default)]
struct Boxes(Arc<AtomicUsize>);

impl GlyphOutlines for Boxes {
    fn outline(&mut self, font: FontHandle, id: u32, size: f32) -> Option<Path> {
        self.0.fetch_add(1, Ordering::Relaxed);
        let (w, h) = (id as f32 * size / 10.0, -size / 2.0);
        (font == FONT).then(|| match id {
            0 => Path::new(),
            _ => poly(&[(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)], true),
        })
    }
}

fn at(id: u32, x: f32, y: f32) -> Glyph {
    Glyph::new(id, Point::new(x, y))
}

fn text(f: impl FnOnce(&mut DisplayList)) -> RenderTarget {
    let mut renderer = CpuRenderer::new();
    renderer.set_glyph_outlines(Boxes::default());
    let mut list = DisplayList::new();
    f(&mut list);
    let mut target = RenderTarget::with_pixels(20, 12, 1.0).unwrap();
    renderer.render(&list, &mut target).unwrap();
    target
}

#[test]
fn b4_glyphs_stand_on_their_origins_at_the_size() {
    let t = text(|l| {
        l.draw_glyphs(
            FONT,
            10.0,
            &[at(2, 1.0, 8.0), at(0, 4.0, 8.0), at(4, 6.0, 9.0)],
            RED,
        );
        l.draw_glyphs(FONT, 20.0, &[at(1, 12.0, 11.0)], GREEN);
    });
    assert!((area(&t) - (10.0 + 20.0 + 20.0)).abs() < 0.1);
    let red = [255, 0, 0, 255];
    assert_eq!(
        (px(&t, 1, 3), px(&t, 2, 7), px(&t, 1, 8)),
        (red, red, [0; 4])
    );
    assert_eq!(
        (px(&t, 6, 4), px(&t, 9, 8), px(&t, 6, 3)),
        (red, red, [0; 4])
    );
    assert_eq!(px(&t, 13, 1), [0, 255, 0, 255]);
}

#[test]
fn b4_positions_are_not_snapped_to_pixels() {
    let t = text(|l| l.draw_glyphs(FONT, 10.0, &[at(2, 1.5, 8.25)], RED));
    near(&t, 1, 5, [128, 0, 0, 128], 2);
    near(&t, 2, 8, [64, 0, 0, 64], 2);
}

#[test]
fn b4_a_brush_spans_the_run_and_glyphs_follow_the_transform() {
    let stops = [GradientStop::new(0.0, RED), GradientStop::new(1.0, BLUE)];
    let brush = Brush::linear(Point::new(0.0, 0.0), Point::new(10.0, 0.0), stops);
    let t = text(|l| {
        l.push_transform(AffineTransform::scale(2.0, 2.0));
        l.draw_glyphs(FONT, 4.0, &[at(5, 0.0, 4.0), at(5, 8.0, 4.0)], &brush);
    });
    assert!((area(&t) - 32.0).abs() < 0.1);
    let (left, right) = (px(&t, 1, 6), px(&t, 18, 6));
    assert!(left[0] > 220 && right[2] > 220, "{left:?} {right:?}");
}

#[test]
fn b4_overlapping_translucent_glyphs_add_up_syrp_choice() {
    let half = Colour::from_argb(0x80ff_0000);
    let t = text(|l| l.draw_glyphs(FONT, 10.0, &[at(4, 0.0, 8.0), at(4, 2.0, 8.0)], half));
    near(&t, 1, 5, [128, 0, 0, 128], 1);
    near(&t, 3, 5, [192, 0, 0, 192], 1);
}

#[test]
fn b4_unknown_fonts_fail_the_render() {
    let other = FontHandle::from_raw(4);
    let mut list = DisplayList::new();
    list.fill_rect(Rect::new(0, 0, 4, 4), RED);
    // Even a run that would not show has to have a font.
    list.draw_glyphs(other, 10.0, &[at(0, 0.0, 0.0)], Colour::TRANSPARENT);
    let mut target = RenderTarget::with_pixels(4, 4, 1.0).unwrap();
    let mut renderer = CpuRenderer::new();
    let unknown = Err(RenderError::UnknownFont(other));
    assert_eq!(renderer.render(&list, &mut target), unknown);
    renderer.set_glyph_outlines(Boxes::default());
    assert_eq!(renderer.render(&list, &mut target), unknown);
    assert_eq!(area(&target), 0.0);
}

#[test]
fn b4_outlines_are_asked_for_once_until_the_source_changes() {
    let asked = Arc::new(AtomicUsize::new(0));
    let mut renderer = CpuRenderer::new();
    let mut list = DisplayList::new();
    list.draw_glyphs(
        FONT,
        10.0,
        &[at(1, 0.0, 9.0), at(2, 3.0, 9.0), at(1, 6.0, 9.0)],
        RED,
    );
    list.draw_glyphs(FONT, 11.0, &[at(1, 9.0, 9.0)], RED);
    let mut target = RenderTarget::with_pixels(20, 12, 1.0).unwrap();
    for total in [3, 6] {
        renderer.set_glyph_outlines(Boxes(Arc::clone(&asked)));
        renderer.render(&list, &mut target).unwrap();
        renderer.render(&list, &mut target).unwrap();
        assert_eq!(asked.load(Ordering::Relaxed), total);
    }
}

#[test]
fn b4_unusable_sizes_and_positions_draw_nothing() {
    let t = text(|l| {
        for size in [0.0, -10.0, f32::NAN, f32::INFINITY] {
            l.draw_glyphs(FONT, size, &[at(4, 1.0, 9.0)], RED);
        }
        l.draw_glyphs(FONT, 10.0, &[at(4, f32::NAN, 9.0), at(1, 1.0, 9.0)], RED);
    });
    assert!((area(&t) - 5.0).abs() < 0.1);
}
