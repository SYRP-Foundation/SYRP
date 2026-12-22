// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2: no list makes `render` panic, or run for very long.

use proptest::prelude::*;
use syrp_geom::{AffineTransform, Point, Rect, RectanglePlacement};
use syrp_gfx_api::ResamplingQuality::{High, Low, Medium};
use syrp_gfx_api::{
    BlendMode, Brush, Cap, Colour, DisplayList, FillRule, FontHandle, Glyph, GradientStop,
    ImageHandle, Join, Path, RenderTarget, Renderer, Stroke,
};
use syrp_render_cpu::{CpuRenderer, GlyphOutlines};

/// Ordinary coordinates, and every magnitude an `f32` has, infinities and NaN included.
fn number() -> impl Strategy<Value = f32> {
    prop_oneof![
        4 => -50.0f32..150.0,
        1 => proptest::num::f32::ANY,
        1 => prop::sample::select(vec![
            0.0, -0.0, 1.0e-30, 1.0e6, -1.0e7, 1.0e9, -1.0e12, 1.0e20, f32::MAX, f32::MIN,
            f32::INFINITY, f32::NEG_INFINITY, f32::NAN,
        ]),
    ]
}

fn numbers() -> impl Strategy<Value = [f32; 8]> {
    prop::array::uniform8(number())
}

fn path(kinds: &[u8], n: &[f32; 8], rule: bool) -> Path {
    let mut p = Path::new();
    for (i, kind) in kinds.iter().enumerate() {
        let at = |k: usize| n[(i * 3 + k) % 8];
        match kind % 5 {
            0 => p.move_to(at(0), at(1)),
            1 => p.line_to(at(0), at(1)),
            2 => p.quad_to(at(0), at(1), at(2), at(3)),
            3 => p.cubic_to(at(0), at(1), at(2), at(3), at(4), at(5)),
            _ => p.close(),
        }
    }
    if rule {
        p.set_fill_rule(FillRule::EvenOdd);
    }
    p
}

fn brush(kind: u8, n: &[f32; 8]) -> Brush {
    let (a, b) = (Point::new(n[0], n[1]), Point::new(n[2], n[3]));
    let stops = (0..kind % 4).map(|i| {
        GradientStop::new(
            n[4 + usize::from(i)],
            Colour::from_argb(u32::from(kind) << 24 | 0xff),
        )
    });
    match kind / 4 % 4 {
        0 => Brush::solid(Colour::from_argb(u32::from(kind) << 24)),
        1 => Brush::linear(a, b, stops),
        2 => Brush::radial(a, n[2], stops),
        _ => Brush::two_point_conical(a, n[4], b, n[5], stops),
    }
}

const IMAGE: ImageHandle = ImageHandle::from_raw(1);

/// A font of triangles, one of them with a far-off corner.
struct Triangles;

impl GlyphOutlines for Triangles {
    fn outline(&mut self, _: FontHandle, id: u32, size: f32) -> Option<Path> {
        let far = if id == 2 { 1.0e9 } else { 1.0 };
        let n = [0.0, 0.0, size, -size, size * far, size, 0.0, 0.0];
        Some(path(&[0, 1, 2, 4], &n, false))
    }
}

fn record(list: &mut DisplayList, op: u8, kinds: &[u8], n: &[f32; 8], k: u8) {
    let p = path(kinds, n, k & 1 == 1);
    let rect = Rect::new(n[0], n[1], n[2], n[3]);
    let m = n.map(f64::from);
    match op % 11 {
        0 => list.fill_rect(rect, &brush(k, n)),
        1 => list.fill_path(&p, &brush(k, n)),
        2 => {
            let s = Stroke::new(n[6])
                .with_join([Join::Miter, Join::Round, Join::Bevel][usize::from(k % 3)])
                .with_cap([Cap::Butt, Cap::Round, Cap::Square][usize::from(k / 3 % 3)])
                .with_miter_limit(n[7])
                .with_dashes(n[..usize::from(k % 4)].iter().copied(), n[5]);
            list.stroke_path(&p, &s, &brush(k, n));
        }
        3 => list.push_clip_rect(rect),
        4 => list.push_clip_path(&p),
        5 => list.push_transform(AffineTransform::new(m[0], m[1], m[2], m[3], m[4], m[5])),
        6 => list.push_layer(
            n[0],
            [BlendMode::Normal, BlendMode::Hue][usize::from(k & 1)],
        ),
        7 => {
            list.pop();
        }
        8 => {
            let quality = [Low, Medium, High];
            let placement = [
                RectanglePlacement::CENTRED,
                RectanglePlacement::STRETCH_TO_FIT,
                RectanglePlacement::CENTRED | RectanglePlacement::FILL_DESTINATION,
            ][kinds.len() % 3];
            list.draw_image(IMAGE, rect, placement, quality[usize::from(k % 3)]);
        }
        9 => {
            list.push_clip_mask(
                IMAGE,
                AffineTransform::new(m[0], m[1], m[2], m[3], m[4], m[5]),
            );
        }
        _ => {
            let glyphs = [0, 1, 2].map(|i| Glyph::new(i as u32, Point::new(n[i], n[i + 1])));
            list.draw_glyphs(FontHandle::from_raw(1), n[6], &glyphs, &brush(k, n));
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..Default::default() })]

    #[test]
    fn b2_no_list_makes_render_panic(
        ops in prop::collection::vec(
            (any::<u8>(), prop::collection::vec(any::<u8>(), 0..6), numbers(), any::<u8>()), 1..12),
        scale in prop::sample::select(vec![1.0e-12, 0.5, 1.0, 1.25, 1.0e12]),
    ) {
        let mut list = DisplayList::new();
        for (op, kinds, n, k) in &ops {
            record(&mut list, *op, kinds, n, *k);
        }
        let mut target = RenderTarget::with_pixels(70, 50, scale).unwrap();
        let start = std::time::Instant::now();
        let mut renderer = CpuRenderer::new();
        renderer.images_mut().insert(IMAGE, 3, 2, &[77; 24]).unwrap();
        renderer.set_glyph_outlines(Triangles);
        renderer.render(&list, &mut target).unwrap();
        prop_assert!(start.elapsed().as_secs() < 20, "took {:?}", start.elapsed());
    }
}

/// Inputs that proptest found, kept whatever its generator does later.
#[test]
fn b2_inputs_that_once_made_render_panic() {
    // Dense dashes across the left edge overflowed the backend's count of edges there.
    let far = [
        0.0,
        123.76958,
        0.0,
        -1.6864869e22,
        0.0,
        126.67711,
        0.3136129,
        -1.0e7,
    ];
    let line = [101.92366, -1.0e7, 0.0, 0.0, 0.0, 0.0, 46.081997, 0.0];
    for (kinds, n, k) in [(&[8, 8][..], far, 78), (&[41], line, 69)] {
        let mut list = DisplayList::new();
        record(&mut list, 2, kinds, &n, k);
        let mut target = RenderTarget::with_pixels(70, 50, 1.0e-12).unwrap();
        CpuRenderer::new().render(&list, &mut target).unwrap();
    }
}
