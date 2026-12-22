// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2: every op without images and glyphs, checked against pixels worked out by hand.

mod common;

use common::{BLUE, GREEN, RED, area, draw, near, poly, px};
use syrp_geom::{AffineTransform, Rect};
use syrp_gfx_api::{BlendMode, DisplayList, FillRule, Path};

fn canvas() -> Rect<i32> {
    Rect::new(0, 0, 40, 40)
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
        });
        assert_eq!(area(&t), 0.0);
    }
    let t = draw(40, 40, |l| {
        l.fill_path(&nan, RED);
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
