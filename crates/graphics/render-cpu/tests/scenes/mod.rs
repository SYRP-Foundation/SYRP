// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The scenes that goldens, the cross-check and the benchmark draw, on a 120 x 90 canvas, with the
//! images and the synthetic font they use. They need no files and no platform maths functions, so
//! every machine draws the same input.
#![allow(dead_code)] // Not every test file that includes this uses all of it.

use syrp_geom::{AffineTransform, Point, Rect, RectanglePlacement};
use syrp_gfx_api::{
    BlendMode, Brush, Cap, Colour, DisplayList, FillRule, FontHandle, Glyph, GradientStop,
    ImageHandle, Join, Path, RenderTarget, ResamplingQuality, Stroke,
};
use syrp_render_cpu::{CpuRenderer, GlyphOutlines, RenderMode};

/// The device scales every scene is drawn at.
pub const SCALES: [f64; 4] = [1.0, 1.25, 1.5, 2.0];

/// An opaque image: smooth colour ramps with noise.
const PHOTO: ImageHandle = ImageHandle::from_raw(1);
/// A soft-edged disc on transparency.
const SPRITE: ImageHandle = ImageHandle::from_raw(2);
const FONT: FontHandle = FontHandle::from_raw(1);

/// A clear target for a scene.
pub fn target(scale: f64) -> RenderTarget {
    RenderTarget::from_logical(120.0, 90.0, scale, true).unwrap()
}

/// A renderer that knows the scenes' images and font.
pub fn renderer(mode: RenderMode) -> CpuRenderer {
    let mut renderer = CpuRenderer::with_mode(mode);
    for (handle, side, pixels) in images() {
        let images = renderer.images_mut();
        images.insert(handle, side, side, &pixels).unwrap();
    }
    renderer.set_glyph_outlines(Font);
    renderer
}

/// The square images: handle, side and premultiplied RGBA8.
pub fn images() -> [(ImageHandle, u32, Vec<u8>); 2] {
    [(PHOTO, 32, photo()), (SPRITE, 24, sprite())]
}

fn photo() -> Vec<u8> {
    let mut noise = 0x5379_7270_u32;
    let mut pixels = Vec::new();
    for (y, x) in (0..32_i32).flat_map(|y| (0..32).map(move |x| (y, x))) {
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let n = (noise >> 24) as i32 % 49 - 24;
        let (r, g, b) = (x * 255 / 31 + n, y * 255 / 31 - n, (x + y) % 8 * 32);
        pixels.extend([r, g, b, 255].map(|c| c.clamp(0, 255) as u8));
    }
    pixels
}

fn sprite() -> Vec<u8> {
    let mut pixels = Vec::new();
    for (y, x) in (0..24).flat_map(|y| (0..24).map(move |x| (y, x))) {
        let (dx, dy) = (x as f32 - 11.5, y as f32 - 11.5);
        let distance = (dx * dx + dy * dy).sqrt() / 11.5;
        let alpha = ((1.0 - distance) * 2.0).clamp(0.0, 1.0);
        pixels.extend([250.0, 120.0, 30.0, 255.0].map(|c: f32| (c * alpha).round() as u8));
    }
    pixels
}

/// Five glyph shapes, `olvax`: a ring, a stem, a chevron, a ring overlapping a stem, and two
/// crossing bars.
pub struct Font;

impl GlyphOutlines for Font {
    fn outline(&mut self, font: FontHandle, id: u32, size: f32) -> Option<Path> {
        let mut out = Path::new();
        glyph_outline(id, 0.0, 0.0, size, &mut out);
        (font == FONT).then_some(out)
    }
}

/// The outline of glyph `id` in the synthetic font, in user units: the em square is scaled by
/// `size` and its origin (left end of the baseline) placed at `(ox, oy)`, y down. Five shapes
/// repeat by `id % 5`: `o` (a ring), `l` (a stem), `v` (a chevron), `a` (a ring with a stem,
/// overlapping under non-zero) and `x` (two crossing bars).
fn glyph_outline(id: u32, ox: f32, oy: f32, size: f32, out: &mut Path) {
    out.clear();
    let pt = |x: f32, y: f32| (ox + x * size, oy - y * size);
    let poly = |out: &mut Path, pts: &[(f32, f32)]| {
        let pts: Vec<_> = pts.iter().map(|&(x, y)| pt(x, y)).collect();
        polygon(out, &pts);
    };
    let ring = |out: &mut Path| {
        let (cx, cy) = pt(0.25, 0.25);
        circle(out, cx, cy, 0.25 * size, false);
        circle(out, cx, cy, 0.16 * size, true);
    };
    match id % 5 {
        0 => ring(out),
        1 => poly(out, &[(0.18, 0.0), (0.18, 0.72), (0.3, 0.72), (0.3, 0.0)]),
        2 => poly(
            out,
            &[
                (0.0, 0.5),
                (0.1, 0.5),
                (0.25, 0.1),
                (0.4, 0.5),
                (0.5, 0.5),
                (0.3, 0.0),
                (0.2, 0.0),
            ],
        ),
        3 => {
            ring(out);
            poly(out, &[(0.4, 0.0), (0.4, 0.5), (0.5, 0.5), (0.5, 0.0)]);
        }
        _ => {
            poly(out, &[(0.0, 0.0), (0.4, 0.5), (0.5, 0.5), (0.1, 0.0)]);
            poly(out, &[(0.4, 0.0), (0.0, 0.5), (0.1, 0.5), (0.5, 0.0)]);
        }
    }
    out.set_fill_rule(FillRule::NonZero);
}

/// Appends a circle of four cubics, clockwise on screen unless `reverse`.
fn circle(p: &mut Path, cx: f32, cy: f32, r: f32, reverse: bool) {
    const K: f32 = 0.552_284_8;
    let s = if reverse { -1.0 } else { 1.0 };
    let k = K * r;
    p.move_to(cx + r, cy);
    p.cubic_to(cx + r, cy + s * k, cx + k, cy + s * r, cx, cy + s * r);
    p.cubic_to(cx - k, cy + s * r, cx - r, cy + s * k, cx - r, cy);
    p.cubic_to(cx - r, cy - s * k, cx - k, cy - s * r, cx, cy - s * r);
    p.cubic_to(cx + k, cy - s * r, cx + r, cy - s * k, cx + r, cy);
    p.close();
}

/// Appends a closed polygon.
fn polygon(p: &mut Path, pts: &[(f32, f32)]) {
    for (i, &(x, y)) in pts.iter().enumerate() {
        if i == 0 {
            p.move_to(x, y);
        } else {
            p.line_to(x, y);
        }
    }
    p.close();
}

fn c(argb: u32) -> Colour {
    Colour::from_argb(argb)
}

fn stops(cols: &[(f32, u32)]) -> Vec<GradientStop> {
    cols.iter()
        .map(|&(o, k)| GradientStop::new(o, c(k)))
        .collect()
}

fn pt(x: f32, y: f32) -> Point<f32> {
    Point::new(x, y)
}

/// Sine and cosine from a fixed Taylor series using only `+`, `*`, `/` and `round`, which IEEE
/// 754 makes bit-exact everywhere. The platform libm is not, and scene geometry must be identical
/// on every OS and architecture so that cross-platform render differences are the renderer's.
fn sin_cos(a: f64) -> (f64, f64) {
    let a = a - std::f64::consts::TAU * (a / std::f64::consts::TAU).round();
    let (mut s, mut c, mut ts, mut tc) = (a, 1.0, a, 1.0);
    for n in 1..14 {
        let n = f64::from(n);
        ts *= -a * a / ((2.0 * n) * (2.0 * n + 1.0));
        tc *= -a * a / ((2.0 * n - 1.0) * (2.0 * n));
        s += ts;
        c += tc;
    }
    (s, c)
}

/// The point at `radius` and angle `a` (radians, clockwise from +x on screen) around a centre.
fn polar(cx: f32, cy: f32, radius: f32, a: f64) -> (f32, f32) {
    let (s, c) = sin_cos(a);
    (cx + radius * c as f32, cy + radius * s as f32)
}

/// A rotation by `a` radians about `(px, py)`, built with [`sin_cos`].
fn rotation_about(a: f64, px: f64, py: f64) -> AffineTransform {
    let (s, c) = sin_cos(a);
    AffineTransform::new(c, -s, px - c * px + s * py, s, c, py - s * px - c * py)
}

fn star(cx: f32, cy: f32, outer: f32, inner: f32, n: u32, rule: FillRule) -> Path {
    let mut p = Path::new();
    let step = std::f64::consts::PI / f64::from(n);
    let pts: Vec<_> = (0..2 * n)
        .map(|i| {
            let r = if i % 2 == 0 { outer } else { inner };
            polar(cx, cy, r, f64::from(i) * step - std::f64::consts::FRAC_PI_2)
        })
        .collect();
    polygon(&mut p, &pts);
    p.set_fill_rule(rule);
    p
}

/// A pentagram drawn as one self-crossing contour, so fill rules differ.
fn pentagram(rule: FillRule) -> Path {
    let mut p = Path::new();
    let pts: Vec<_> = (0..5)
        .map(|i| {
            let a = f64::from(i * 2 % 5) * std::f64::consts::TAU / 5.0;
            polar(60.0, 47.0, 40.0, a - std::f64::consts::FRAC_PI_2)
        })
        .collect();
    polygon(&mut p, &pts);
    p.set_fill_rule(rule);
    p
}

fn disc(cx: f32, cy: f32, r: f32) -> Path {
    let mut p = Path::new();
    circle(&mut p, cx, cy, r, false);
    p
}

fn text(list: &mut DisplayList, s: &str, x: f32, y: f32, size: f32, brush: &Brush) {
    let glyphs: Vec<_> = s
        .bytes()
        .enumerate()
        .map(|(i, b)| {
            let id = b"olvax".iter().position(|&g| g == b).unwrap_or(0) as u32;
            Glyph::new(id, pt(x + i as f32 * 0.62 * size, y))
        })
        .collect();
    list.draw_glyphs(FONT, size, &glyphs, brush);
}

fn backdrop(l: &mut DisplayList) {
    let b = Brush::linear(
        pt(0.0, 0.0),
        pt(120.0, 90.0),
        stops(&[(0.0, 0xff20_4080), (1.0, 0xffe0_c060)]),
    );
    l.fill_rect(Rect::new(0.0, 0.0, 120.0, 90.0), &b);
}

type Build = fn(&mut DisplayList);

const SCENES: [(&str, Build); 21] = [
    ("rects_solid", |l| {
        l.fill_rect(Rect::new(4.0, 4.0, 60.0, 40.0), c(0xffd0_3030));
        l.fill_rect(Rect::new(30.5, 20.25, 60.0, 40.0), c(0x8030_60d0));
        l.fill_rect(Rect::new(70.3, 60.7, 45.1, 25.6), c(0xff20_a040));
    }),
    ("path_star_nonzero", |l| {
        l.fill_path(&pentagram(FillRule::NonZero), c(0xff30_3090))
    }),
    ("path_star_evenodd", |l| {
        l.fill_path(&pentagram(FillRule::EvenOdd), c(0xff90_3030))
    }),
    ("path_cubic_blob", |l| {
        let mut p = Path::new();
        p.move_to(10.0, 45.0);
        p.cubic_to(10.0, -10.0, 110.0, 10.0, 100.0, 45.0);
        p.cubic_to(95.0, 95.0, 40.0, 70.0, 60.0, 50.0);
        p.quad_to(20.0, 100.0, 10.0, 45.0);
        p.close();
        l.fill_path(&p, c(0xff10_8070));
    }),
    ("stroke_joins_caps", |l| {
        let mut p = Path::new();
        polygon(&mut p, &[(10.0, 70.0), (30.0, 15.0), (50.0, 70.0)]);
        let mut open = Path::new();
        open.move_to(65.0, 70.0);
        open.line_to(85.0, 15.0);
        open.line_to(105.0, 70.0);
        l.stroke_path(&p, &Stroke::new(8.0).with_join(Join::Miter), c(0xff40_4040));
        let round = Stroke::new(8.0).with_join(Join::Round).with_cap(Cap::Round);
        l.stroke_path(&open, &round, c(0xffc0_6020));
        let bevel = Stroke::new(3.0)
            .with_join(Join::Bevel)
            .with_cap(Cap::Square);
        l.stroke_path(&open, &bevel, c(0xff20_20c0));
    }),
    ("stroke_dashes", |l| {
        let dashed = Stroke::new(3.0).with_dashes([8.0, 4.0, 2.0, 4.0], 3.0);
        l.stroke_path(&disc(60.0, 45.0, 35.0), &dashed, c(0xff60_2080));
        let fine = Stroke::new(1.0).with_dashes([3.0, 3.0], 0.0);
        l.stroke_path(
            &star(60.0, 45.0, 25.0, 10.0, 6, FillRule::NonZero),
            &fine,
            Colour::BLACK,
        );
    }),
    ("stroke_hairlines", |l| {
        for i in 0..12 {
            let mut p = Path::new();
            let x = 5.0 + i as f32 * 9.5;
            p.move_to(x, 5.0);
            p.line_to(x + 20.0, 85.0);
            let w = [0.25, 0.5, 1.0][i % 3];
            l.stroke_path(&p, &Stroke::new(w), Colour::BLACK);
        }
    }),
    ("gradient_linear", |l| {
        let b = Brush::linear(
            pt(10.0, 0.0),
            pt(110.0, 0.0),
            stops(&[(0.0, 0xffff_0000), (0.5, 0xff00_ff00), (1.0, 0x0000_00ff)]),
        );
        l.fill_rect(Rect::new(0.0, 0.0, 120.0, 90.0), &b);
    }),
    ("gradient_radial", |l| {
        let b = Brush::radial(
            pt(60.0, 45.0),
            40.0,
            stops(&[(0.0, 0xffff_ffff), (0.7, 0xff30_60c0), (1.0, 0x0030_60c0)]),
        );
        l.fill_rect(Rect::new(0.0, 0.0, 120.0, 90.0), &b);
    }),
    ("gradient_conical", |l| {
        let b = Brush::two_point_conical(
            pt(40.0, 40.0),
            5.0,
            pt(70.0, 50.0),
            40.0,
            stops(&[(0.0, 0xffff_e000), (1.0, 0xff80_0040)]),
        );
        l.fill_path(&disc(65.0, 48.0, 38.0), &b);
    }),
    ("gradient_hard_stop_path", |l| {
        let b = Brush::linear(
            pt(20.0, 10.0),
            pt(100.0, 80.0),
            stops(&[
                (0.0, 0xff00_8080),
                (0.5, 0xff00_8080),
                (0.5, 0xfff0_a000),
                (1.0, 0xff80_2000),
            ]),
        );
        l.fill_path(&star(60.0, 45.0, 42.0, 18.0, 7, FillRule::NonZero), &b);
    }),
    ("glyphs_solid", |l| {
        let ink = Brush::solid(c(0xff10_1010));
        text(l, "olvax", 6.0, 30.0, 20.0, &ink);
        text(l, "axolotl", 6.0, 55.0, 12.0, &ink);
        text(l, "lava olla vox", 6.0, 80.0, 7.0, &ink);
    }),
    ("glyphs_gradient_rotated", |l| {
        backdrop(l);
        l.push_transform(rotation_about(-0.2, 60.0, 45.0));
        let b = Brush::linear(
            pt(0.0, 30.0),
            pt(0.0, 70.0),
            stops(&[(0.0, 0xffff_ffff), (1.0, 0xffff_d040)]),
        );
        text(l, "volvox", 10.0, 60.0, 24.0, &b);
        l.pop();
    }),
    ("image_stretched", |l| {
        let fit = RectanglePlacement::STRETCH_TO_FIT;
        l.draw_image(
            PHOTO,
            Rect::new(5.0, 5.0, 110.0, 80.0),
            fit,
            ResamplingQuality::Medium,
        );
    }),
    ("image_nearest_rotated", |l| {
        l.push_transform(rotation_about(0.3, 60.0, 45.0));
        let fit = RectanglePlacement::STRETCH_TO_FIT;
        l.draw_image(
            PHOTO,
            Rect::new(30.0, 15.0, 60.0, 60.0),
            fit,
            ResamplingQuality::Low,
        );
        l.pop();
    }),
    ("image_alpha_centred", |l| {
        backdrop(l);
        let place = RectanglePlacement::CENTRED;
        l.draw_image(
            SPRITE,
            Rect::new(10.0, 10.0, 100.0, 70.0),
            place,
            ResamplingQuality::High,
        );
        l.draw_image(
            SPRITE,
            Rect::new(2.0, 60.0, 24.0, 24.0),
            place,
            ResamplingQuality::Medium,
        );
    }),
    ("clip_rects_nested", |l| {
        l.push_clip_rect(Rect::new(10.5, 10.5, 100.0, 70.0));
        backdrop(l);
        l.push_transform(rotation_about(0.4, 60.0, 45.0));
        l.push_clip_rect(Rect::new(30.0, 25.0, 60.0, 40.0));
        l.fill_rect(Rect::new(0.0, 0.0, 120.0, 90.0), c(0xc0ff_ffff));
        l.pop_all();
    }),
    ("clip_path_mixed", |l| {
        l.push_clip_path(&star(60.0, 45.0, 44.0, 20.0, 5, FillRule::NonZero));
        let fit = RectanglePlacement::FILL_DESTINATION;
        l.draw_image(
            PHOTO,
            Rect::new(0.0, 0.0, 120.0, 90.0),
            fit,
            ResamplingQuality::Medium,
        );
        l.push_clip_path(&disc(60.0, 45.0, 22.0));
        l.fill_rect(Rect::new(0.0, 0.0, 120.0, 90.0), c(0x8000_0000));
        l.pop_all();
    }),
    ("clip_mask_layer", |l| {
        backdrop(l);
        // The sprite's soft disc, stretched over the canvas.
        l.push_clip_mask(SPRITE, AffineTransform::new(5.0, 0.0, 0.0, 0.0, 3.75, 0.0));
        l.push_layer(1.0, BlendMode::Normal);
        l.fill_rect(Rect::new(0.0, 0.0, 120.0, 90.0), c(0xffff_ffff));
        l.fill_path(&disc(60.0, 45.0, 20.0), c(0xffa0_1040));
        l.pop_all();
    }),
    ("layer_opacity", |l| {
        backdrop(l);
        l.push_layer(0.5, BlendMode::Normal);
        l.fill_path(&disc(45.0, 45.0, 30.0), c(0xffff_0000));
        l.fill_path(&disc(75.0, 45.0, 30.0), c(0xff00_00ff));
        l.pop();
    }),
    ("layer_blend", |l| {
        backdrop(l);
        l.push_layer(1.0, BlendMode::Multiply);
        l.fill_path(&disc(45.0, 40.0, 28.0), c(0xffff_8040));
        l.pop();
        l.push_layer(0.8, BlendMode::Screen);
        l.push_clip_rect(Rect::new(50.0, 20.0, 60.0, 60.0));
        l.fill_path(&disc(75.0, 50.0, 28.0), c(0xff40_80ff));
        l.pop_all();
    }),
];

/// Every scene by name, in a fixed order.
pub fn scenes() -> Vec<(&'static str, DisplayList)> {
    let record = |(name, build): (_, Build)| {
        let mut list = DisplayList::new();
        build(&mut list);
        (name, list)
    };
    SCENES.map(record).into()
}
