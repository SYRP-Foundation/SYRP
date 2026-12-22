// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2: every op without images and glyphs, checked against pixels worked out by hand.

mod common;

use common::{BLUE, GREEN, RED, area, draw, near, poly, px};
use syrp_geom::{AffineTransform, Point, Rect};
use syrp_gfx_api::{
    BlendMode, Brush, Cap, Colour, DisplayList, FillRule, GradientStop, Join, Path, Stroke,
};

fn canvas() -> Rect<i32> {
    Rect::new(0, 0, 40, 40)
}

fn stops(colours: &[(f32, Colour)]) -> Vec<GradientStop> {
    colours
        .iter()
        .map(|&(at, c)| GradientStop::new(at, c))
        .collect()
}

#[test]
fn b2_fill_rect_covers_fractions_of_pixels() {
    let t = draw(40, 40, |l| l.fill_rect(Rect::new(2.5, 3.0, 4.0, 4.25), RED));
    for (x, y, alpha) in [(2, 4, 128), (3, 4, 255), (6, 4, 128), (3, 7, 64), (7, 4, 0)] {
        assert!(px(&t, x, y)[3].abs_diff(alpha) <= 1, "({x}, {y})");
    }
    assert!((area(&t) - 17.0).abs() < 0.1);
}

#[test]
fn b2_fill_path_follows_the_fill_rule() {
    // Two squares, one inside the other, both clockwise.
    let mut p = poly(&[(0.0, 0.0), (30.0, 0.0), (30.0, 30.0), (0.0, 30.0)], true);
    p.move_to(10.0, 10.0);
    for (x, y) in [(20.0, 10.0), (20.0, 20.0), (10.0, 20.0)] {
        p.line_to(x, y);
    }
    p.close();
    assert_eq!(area(&draw(40, 40, |l| l.fill_path(&p, RED))), 900.0);
    p.set_fill_rule(FillRule::EvenOdd);
    let t = draw(40, 40, |l| l.fill_path(&p, RED));
    assert_eq!((area(&t), px(&t, 15, 15)[3]), (800.0, 0));
}

#[test]
fn b2_fill_path_draws_curves_and_closes_open_subpaths() {
    // Curves are flattened to within a quarter of a pixel, which costs a little area.
    // The area under a quadratic arch is two thirds of its control triangle's.
    let mut quad = Path::new();
    quad.move_to(0.0, 30.0);
    quad.quad_to(15.0, 0.0, 30.0, 30.0);
    assert!((area(&draw(40, 40, |l| l.fill_path(&quad, RED))) - 300.0).abs() < 8.0);
    // A cubic with both control points above the ends covers 3/5 of width times height.
    let mut cubic = Path::new();
    cubic.move_to(0.0, 30.0);
    cubic.cubic_to(0.0, 0.0, 30.0, 0.0, 30.0, 30.0);
    let want = 30.0 * 30.0 * 0.6;
    assert!((area(&draw(40, 40, |l| l.fill_path(&cubic, RED))) - want).abs() < 8.0);
}

#[test]
fn b2_stroke_width_caps_and_joins() {
    let line = poly(&[(10.0, 20.0), (30.0, 20.0)], false);
    let stroked = |path: &Path, s: Stroke| area(&draw(40, 40, |l| l.stroke_path(path, &s, RED)));
    let pi = std::f64::consts::PI;
    assert_eq!(stroked(&line, Stroke::new(6.0)), 120.0);
    assert_eq!(
        stroked(&line, Stroke::new(6.0).with_cap(Cap::Square)),
        156.0
    );
    let round = stroked(&line, Stroke::new(6.0).with_cap(Cap::Round));
    assert!((round - 120.0 - 9.0 * pi).abs() < 1.5, "{round}");

    // A right-angled corner: 4 x 4 is missing outside a bevel's half, a miter fills it.
    let corner = poly(&[(5.0, 30.0), (30.0, 30.0), (30.0, 5.0)], false);
    let with = |j| stroked(&corner, Stroke::new(8.0).with_join(j));
    let body = 25.0 * 8.0 * 2.0 - 16.0;
    assert!((with(Join::Miter) - body - 16.0).abs() < 0.2);
    assert!((with(Join::Bevel) - body - 8.0).abs() < 0.2);
    assert!((with(Join::Round) - body - 4.0 * pi).abs() < 1.0);
    // A right angle's miter is sqrt(2) widths long, so a limit of 1.4 cuts it off.
    let limit = |m| stroked(&corner, Stroke::new(8.0).with_miter_limit(m));
    assert!((limit(1.5) - with(Join::Miter)).abs() < 0.1);
    assert!((limit(1.4) - with(Join::Bevel)).abs() < 0.1);
}

#[test]
fn b2_stroke_dashes_and_phase() {
    let line = poly(&[(0.0, 5.0), (40.0, 5.0)], false);
    let on = |lengths: &[f32], offset: f32| -> String {
        let s = Stroke::new(2.0).with_dashes(lengths.iter().copied(), offset);
        let t = draw(40, 10, |l| l.stroke_path(&line, &s, RED));
        (0..20)
            .map(|x| if px(&t, x, 5)[3] == 255 { '#' } else { '.' })
            .collect()
    };
    assert_eq!(on(&[4.0, 2.0], 0.0), "####..####..####..##");
    assert_eq!(on(&[4.0, 2.0], 3.0), "#..####..####..####.");
    assert_eq!(on(&[4.0, 2.0], -1.0), ".####..####..####..#");
    assert_eq!(
        on(&[3.0], 0.0),
        "###...###...###...##",
        "an odd list alternates"
    );
    assert_eq!(on(&[1.0, 1.0, 4.0, 2.0], 0.0), "#.####..#.####..#.##");
    assert_eq!(on(&[], 0.0), "#".repeat(20));
    assert_eq!(on(&[0.0, 0.0], 0.0), "#".repeat(20), "no length: solid");
}

#[test]
fn b2_too_many_dashes_are_drawn_solid_syrp_choice() {
    let line = poly(&[(0.0, 5.0), (40.0, 5.0)], false);
    let s = Stroke::new(2.0).with_dashes([1.0e-6, 1.0e-6], 0.0);
    assert_eq!(area(&draw(40, 10, |l| l.stroke_path(&line, &s, RED))), 80.0);
    // Dashes on the left edge, more than the backend can count there.
    let line = poly(&[(0.0, 5.0), (0.0, 4.0)], false);
    let s = Stroke::new(2.0)
        .with_cap(Cap::Square)
        .with_dashes([1.0e-5], 0.0);
    assert_eq!(area(&draw(40, 10, |l| l.stroke_path(&line, &s, RED))), 3.0);
}

#[test]
fn b2_hairlines_keep_a_quarter_of_their_colour_syrp_choice() {
    let line = poly(&[(0.0, 5.5), (40.0, 5.5)], false);
    let alpha = |width: f32, scale: f64| {
        let t = draw(40, 10, |l| {
            l.push_transform(AffineTransform::scale(scale, scale));
            let line = line.as_view().points();
            let by = |p: Point<f32>| (p.x / scale as f32, p.y / scale as f32);
            l.stroke_path(
                &poly(&[by(line[0]), by(line[1])], false),
                &Stroke::new(width),
                RED,
            );
        });
        px(&t, 20, 5)[3]
    };
    assert_eq!(alpha(1.0, 1.0), 255);
    assert!(alpha(0.5, 1.0).abs_diff(128) <= 1);
    for (width, scale) in [
        (0.25, 1.0),
        (0.01, 1.0),
        (1.0e-20, 1.0),
        (1.0, 0.01),
        (0.002, 5.0),
    ] {
        assert!(alpha(width, scale).abs_diff(64) <= 1, "{width} at {scale}");
    }
    assert_eq!(alpha(0.0, 1.0), 0, "a stroke without width draws nothing");
}

#[test]
fn b2_strokes_scale_with_the_transform_and_keep_their_gradient() {
    // A circle under a quarter turn and a scale of 8: the case where the backend's own
    // tolerance would be 8 times too coarse.
    let mut ring = Path::new();
    let k = 0.552_284_8;
    ring.move_to(2.0, 0.0);
    ring.cubic_to(2.0, 2.0 * k, 2.0 * k, 2.0, 0.0, 2.0);
    ring.cubic_to(-2.0 * k, 2.0, -2.0, 2.0 * k, -2.0, 0.0);
    ring.cubic_to(-2.0, -2.0 * k, -2.0 * k, -2.0, 0.0, -2.0);
    ring.cubic_to(2.0 * k, -2.0, 2.0, -2.0 * k, 2.0, 0.0);
    ring.close();
    let ramp = Brush::linear(
        Point::new(0.0, -2.0),
        Point::new(0.0, 2.0),
        stops(&[(0.0, RED), (1.0, BLUE)]),
    );
    let t = draw(40, 40, |l| {
        l.push_transform(AffineTransform::new(0.0, -8.0, 20.0, 8.0, 0.0, 20.0));
        l.stroke_path(&ring, &Stroke::new(0.5), &ramp);
    });
    // Radii 14 and 18.
    let want = std::f64::consts::PI * (18.0 * 18.0 - 14.0 * 14.0);
    assert!((area(&t) - want).abs() < 8.0, "{} is not {want}", area(&t));
    // User y grows to the left, so the right side has the gradient's start.
    assert!(px(&t, 36, 20)[0] > 240 && px(&t, 3, 20)[2] > 240);
}

#[test]
fn b2_transforms_nest_innermost_first() {
    let t = draw(40, 40, |l| {
        l.push_transform(AffineTransform::translation(10.0, 0.0));
        l.push_transform(AffineTransform::scale(2.0, 3.0));
        l.fill_rect(Rect::new(1, 1, 2, 2), RED);
        l.pop();
        l.fill_rect(Rect::new(0, 20, 2, 2), BLUE);
        l.pop();
        l.fill_rect(Rect::new(0, 0, 1, 1), GREEN);
    });
    for (x, y, c) in [(12, 3, RED), (15, 8, RED), (10, 20, BLUE), (0, 0, GREEN)] {
        let [r, g, b, a] = c.to_rgba();
        assert_eq!(px(&t, x, y), [r, g, b, a], "({x}, {y})");
    }
    assert_eq!(area(&t), 4.0 * 6.0 + 4.0 + 1.0);
}

#[test]
fn b2_clips_intersect_until_popped() {
    let t = draw(40, 40, |l| {
        l.push_clip_rect(Rect::new(0, 0, 20, 20));
        l.push_clip_path(&poly(
            &[(10.0, 0.0), (40.0, 0.0), (40.0, 40.0), (10.0, 40.0)],
            true,
        ));
        l.fill_rect(canvas(), RED);
        l.pop();
        l.fill_rect(Rect::new(0, 0, 40, 1), GREEN);
        l.pop();
        l.fill_rect(Rect::new(30, 30, 10, 10), BLUE);
    });
    assert_eq!(area(&t), 10.0 * 20.0 + 10.0 + 100.0);
    assert_eq!(px(&t, 9, 1)[3], 0);
    assert_eq!(px(&t, 10, 1), [255, 0, 0, 255]);
}

#[test]
fn b2_clip_paths_follow_their_fill_rule_and_transform() {
    let mut p = poly(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)], true);
    p.move_to(2.0, 2.0);
    for (x, y) in [(8.0, 2.0), (8.0, 8.0), (2.0, 8.0)] {
        p.line_to(x, y);
    }
    p.close();
    p.set_fill_rule(FillRule::EvenOdd);
    let t = draw(40, 40, |l| {
        l.push_transform(AffineTransform::scale(2.0, 2.0));
        l.push_clip_path(&p);
        l.fill_rect(canvas(), RED);
    });
    assert_eq!(area(&t), 400.0 - 144.0);
}

#[test]
fn b2_layers_fade_as_one() {
    let t = draw(40, 40, |l| {
        l.push_layer(0.5, BlendMode::Normal);
        l.fill_rect(Rect::new(0, 0, 20, 10), RED);
        l.fill_rect(Rect::new(10, 0, 20, 10), BLUE);
    });
    near(&t, 5, 5, [128, 0, 0, 128], 1);
    near(&t, 15, 5, [0, 0, 128, 128], 1);
}

#[test]
fn b2_every_blend_mode_matches_its_formula() {
    use BlendMode as B;
    // Backdrop and layer, opaque, as (r, g, b); results from the W3C compositing formulas.
    let (back, front) = ([200u8, 100, 40], [50u8, 150, 220]);
    let f = |v: u8| f64::from(v) / 255.0;
    let hard = |b: f64, s: f64| {
        if s <= 0.5 {
            2.0 * b * s
        } else {
            b + (2.0 * s - 1.0) - b * (2.0 * s - 1.0)
        }
    };
    let soft = |b: f64, s: f64| {
        let d = if b <= 0.25 {
            ((16.0 * b - 12.0) * b + 4.0) * b
        } else {
            b.sqrt()
        };
        if s <= 0.5 {
            b - (1.0 - 2.0 * s) * b * (1.0 - b)
        } else {
            b + (2.0 * s - 1.0) * (d - b)
        }
    };
    type Channel<'a> = &'a dyn Fn(f64, f64) -> f64;
    let separable: [(B, Channel<'_>); 12] = [
        (B::Normal, &|_, s| s),
        (B::Multiply, &|b, s| b * s),
        (B::Screen, &|b, s| b + s - b * s),
        (B::Overlay, &|b, s| hard(s, b)),
        (B::Darken, &f64::min),
        (B::Lighten, &f64::max),
        (B::ColourDodge, &|b, s| (b / (1.0 - s)).min(1.0)),
        (B::ColourBurn, &|b, s| 1.0 - ((1.0 - b) / s).min(1.0)),
        (B::HardLight, &hard),
        (B::SoftLight, &soft),
        (B::Difference, &|b, s| (b - s).abs()),
        (B::Exclusion, &|b, s| b + s - 2.0 * b * s),
    ];
    // Hue to luminosity, from the same specification's `SetLum` and `SetSat`.
    let lum = |c: [f64; 3]| 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
    let max = |c: [f64; 3]| c[0].max(c[1]).max(c[2]);
    let min = |c: [f64; 3]| c[0].min(c[1]).min(c[2]);
    let sat = |c: [f64; 3]| max(c) - min(c);
    let set_sat = |c: [f64; 3], s: f64| c.map(|v| (v - min(c)) * s / sat(c));
    let set_lum = |c: [f64; 3], l: f64| {
        let c = c.map(|v| v + l - lum(c));
        let (lo, hi) = (min(c), max(c));
        c.map(|v| {
            let v = if lo < 0.0 {
                l + (v - l) * l / (l - lo)
            } else {
                v
            };
            if hi > 1.0 {
                l + (v - l) * (1.0 - l) / (hi - l)
            } else {
                v
            }
        })
    };
    let (b, s) = (back.map(f), front.map(f));
    let mut cases: Vec<(B, [f64; 3])> = separable
        .iter()
        .map(|(mode, blend)| (*mode, [0, 1, 2].map(|i| blend(b[i], s[i]))))
        .collect();
    cases.push((B::Hue, set_lum(set_sat(s, sat(b)), lum(b))));
    cases.push((B::Saturation, set_lum(set_sat(b, sat(s)), lum(b))));
    cases.push((B::Colour, set_lum(s, lum(b))));
    cases.push((B::Luminosity, set_lum(b, lum(s))));
    for (mode, want) in cases {
        let t = draw(4, 4, |l| {
            l.fill_rect(canvas(), Colour::from_rgba(back[0], back[1], back[2], 255));
            l.push_layer(1.0, mode);
            l.fill_rect(
                canvas(),
                Colour::from_rgba(front[0], front[1], front[2], 255),
            );
        });
        let [r, g, b] = want.map(|v| (v * 255.0).round() as u8);
        println!("{mode:?}");
        near(&t, 1, 1, [r, g, b, 255], 3);
    }
}

#[test]
fn b2_gradients_place_their_stops() {
    let ends = stops(&[(0.0, RED), (1.0, BLUE)]);
    let (o, c) = (Point::new(0.0, 0.0), Point::new(20.0, 20.0));
    let linear = Brush::linear(o, Point::new(40.0, 0.0), ends.clone());
    let radial = Brush::radial(c, 20.0, ends.clone());
    let conical = Brush::two_point_conical(c, 5.0, c, 15.0, ends);
    let fill = |b: &Brush| draw(40, 40, |l| l.fill_rect(canvas(), b));
    let ramp = |t: f64| [(255.0 * (1.0 - t)) as u8, 0, (255.0 * t) as u8, 255];
    let t = fill(&linear);
    near(&t, 10, 3, ramp(10.5 / 40.0), 2);
    near(&t, 30, 39, ramp(30.5 / 40.0), 2);
    let t = fill(&radial);
    near(&t, 20, 20, ramp(0.03), 5);
    near(&t, 30, 20, ramp(10.5 / 20.0), 3);
    near(&t, 0, 0, ramp(1.0), 0);
    let t = fill(&conical);
    near(&t, 22, 20, ramp(0.0), 0);
    near(&t, 30, 20, ramp(0.55), 3);
    near(&t, 37, 20, ramp(1.0), 0);
}

#[test]
fn b2_gradients_without_extent_paint_their_last_stop_syrp_choice() {
    let (p, ends) = (Point::new(5.0, 5.0), stops(&[(0.0, RED), (1.0, BLUE)]));
    let nan = Point::new(f32::NAN, 0.0);
    for (brush, want) in [
        (Brush::linear(p, p, ends.clone()), [0, 0, 255, 255]),
        (Brush::radial(p, 0.0, ends.clone()), [0, 0, 255, 255]),
        (
            Brush::two_point_conical(p, 3.0, p, 3.0, ends.clone()),
            [0, 0, 255, 255],
        ),
        (
            Brush::radial(p, 9.0, stops(&[(0.3, GREEN)])),
            [0, 255, 0, 255],
        ),
        (Brush::radial(p, 9.0, []), [0; 4]),
        (Brush::linear(nan, p, ends.clone()), [0; 4]),
        (Brush::radial(p, f32::INFINITY, ends), [0; 4]),
    ] {
        let t = draw(4, 4, |l| l.fill_rect(canvas(), &brush));
        assert_eq!(px(&t, 1, 1), want, "{brush:?}");
    }
}

#[test]
fn b2_open_scopes_close_at_the_end() {
    let record = |l: &mut DisplayList| {
        l.push_transform(AffineTransform::translation(3.0, 3.0));
        l.push_layer(0.5, BlendMode::Normal);
        l.push_clip_rect(Rect::new(0, 0, 9, 9));
        l.fill_rect(canvas(), RED);
    };
    let closed = draw(40, 40, |l| {
        record(l);
        l.pop_all();
    });
    assert_eq!(draw(40, 40, record), closed);
    assert_eq!(px(&closed, 5, 5)[3], 128);
}

#[test]
fn b2_unusable_shapes_and_transforms_draw_nothing_and_clip_everything_syrp_choice() {
    let nan = poly(&[(0.0, 0.0), (f32::NAN, 9.0), (9.0, 9.0)], true);
    let flat = AffineTransform::scale(1.0, 0.0);
    let clips: [&dyn Fn(&mut DisplayList); 5] = [
        &|l| l.push_clip_path(&nan),
        &|l| l.push_clip_path(&Path::new()),
        &|l| l.push_clip_rect(Rect::new(0.0, f32::INFINITY, 1.0, 1.0)),
        &|l| l.push_clip_rect(Rect::new(4, 4, 0, 9)),
        &|l| l.push_transform(flat),
    ];
    for clip in clips {
        let t = draw(40, 40, |l| {
            clip(l);
            l.fill_rect(canvas(), RED);
            l.stroke_path(
                &poly(&[(0.0, 0.0), (9.0, 9.0)], false),
                &Stroke::new(2.0),
                RED,
            );
        });
        assert_eq!(area(&t), 0.0);
    }
    let t = draw(40, 40, |l| {
        l.fill_path(&nan, RED);
        l.stroke_path(&nan, &Stroke::new(2.0), RED);
        // A rectangle whose far edges overflow an `f32` still covers the canvas.
        l.fill_rect(Rect::new(1.0, 0.0, f32::MAX, f32::MAX), BLUE);
    });
    assert_eq!(area(&t), 39.0 * 40.0);
}

#[test]
fn b2_curves_far_outside_are_drawn_as_lines_syrp_choice() {
    // As a curve this would need about 1e19 segments. The right half is inside either way.
    let mut p = Path::new();
    p.move_to(20.0, -1.0e30);
    p.quad_to(1.0e38, 0.0, 20.0, 1.0e30);
    p.line_to(1.0e30, 1.0e30);
    p.line_to(1.0e30, -1.0e30);
    p.close();
    let t = draw(40, 40, |l| l.fill_path(&p, RED));
    assert_eq!((px(&t, 10, 20)[3], px(&t, 30, 20)[3]), (0, 255));
}

#[test]
fn b2_deep_nesting_renders() {
    let t = draw(8, 8, |l| {
        for _ in 0..300 {
            l.push_layer(1.0, BlendMode::Normal);
            l.push_clip_rect(canvas());
            l.push_transform(AffineTransform::IDENTITY);
        }
        l.fill_rect(canvas(), RED);
    });
    assert_eq!(area(&t), 64.0);
}

/// Both once took gigabytes or seconds; the fuzz test found them.
#[test]
fn b2_costly_shapes_stay_cheap() {
    // A curve that is out of reach only through the point it starts from.
    let mut p = Path::new();
    p.move_to(0.0, 0.0);
    p.line_to(30.0, f32::MIN);
    p.quad_to(-20.0, 30.0, 35.0, 30.0);
    // Thousands of dashes, each with a round cap as wide as a stroke gets.
    let line = poly(&[(0.0, 0.0), (1.0e6, 0.0)], false);
    let wide = Stroke::new(1.0e6)
        .with_cap(Cap::Round)
        .with_dashes([0.0, 80.0], 0.0);
    let start = std::time::Instant::now();
    let t = draw(40, 40, |l| {
        l.fill_path(&p, RED);
        l.stroke_path(&line, &wide, RED);
    });
    assert_eq!(area(&t), 1600.0);
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
}

#[test]
fn b2_tens_of_thousands_of_edges_beside_the_target_add_up() {
    // Shapes that all cross the left edge in the same direction, some of them open.
    let mut p = Path::new();
    for i in 0..35_000 {
        p.move_to(-5.0, 2.0);
        p.line_to(8.0, 2.0);
        p.quad_to(8.0, 5.0, 8.0, 8.0);
        p.line_to(-5.0, 8.0);
        if i % 2 == 0 {
            p.close();
        }
    }
    let turn = AffineTransform::new(0.0, 1.0, 0.0, 1.0, 0.0, 0.0);
    let brush = Brush::linear(
        Point::new(0.0, 0.0),
        Point::new(0.0, 10.0),
        [GradientStop::new(0.5, RED), GradientStop::new(0.5, BLUE)],
    );
    let t = draw(20, 20, |l| {
        l.push_transform(AffineTransform::scale(2.0, 2.0));
        l.push_clip_path(&p);
        l.fill_path(&p, &brush);
    });
    assert_eq!((area(&t), px(&t, 0, 7)), (192.0, [255, 0, 0, 255]));
    assert_eq!(px(&t, 15, 12), [0, 0, 255, 255]);
    let turned = draw(20, 20, |l| {
        l.push_transform(turn);
        l.fill_path(&p, RED);
    });
    assert_eq!((area(&turned), px(&turned, 2, 7)), (48.0, [255, 0, 0, 255]));
    let stroked = draw(20, 20, |l| {
        l.push_transform(AffineTransform::scale(2.0, 2.0));
        l.stroke_path(&p, &Stroke::new(1.0), &brush);
    });
    assert_eq!(
        (px(&stroked, 3, 4), px(&stroked, 3, 8)),
        ([255, 0, 0, 255], [0; 4])
    );
    assert_eq!(px(&stroked, 3, 16), [0, 0, 255, 255]);
}
