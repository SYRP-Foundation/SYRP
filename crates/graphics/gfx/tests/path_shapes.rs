// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-3.1-01 B1: the shape builders.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use proptest::prelude::*;
use syrp_geom::{AffineTransform, Line, Point, Rect};
use syrp_gfx::{PathExt, RectCorners};
use syrp_gfx_api::{FillRule, Path, PathEl, PathVerb};

fn p(x: f32, y: f32) -> Point<f32> {
    Point::new(x, y)
}

fn build(f: impl FnOnce(&mut Path)) -> Path {
    let mut path = Path::new();
    f(&mut path);
    path
}

fn near(a: Point<f32>, b: Point<f32>) -> bool {
    a.distance_from(b) < 1e-3
}

fn assert_points(path: &Path, want: &[Point<f32>]) {
    let got = path.as_view().points();
    assert_eq!(got.len(), want.len(), "{got:?}");
    for (g, w) in got.iter().zip(want) {
        assert!(near(*g, *w), "got {got:?}, want {want:?}");
    }
}

/// Samples every segment densely, in `f64`.
fn samples(path: &Path) -> Vec<Point<f64>> {
    let mut out = Vec::new();
    let (mut at, mut start) = (Point::new(0.0, 0.0), Point::new(0.0, 0.0));
    let mut line = |from: Point<f64>, to: Point<f64>| {
        out.extend((0..=64).map(|i| from + (to - from) * (f64::from(i) / 64.0)));
    };
    let mut curves = Vec::new();
    for el in path.as_view().elements() {
        match el {
            PathEl::MoveTo(q) => {
                at = q.cast();
                start = at;
            }
            PathEl::LineTo(q) => {
                line(at, q.cast());
                at = q.cast();
            }
            PathEl::CubicTo(a, b, c) => {
                let (a, b, c): (Point<f64>, Point<f64>, Point<f64>) =
                    (a.cast(), b.cast(), c.cast());
                curves.extend((0..=64).map(|i| {
                    let t = f64::from(i) / 64.0;
                    let u = 1.0 - t;
                    at * (u * u * u)
                        + a * (3.0 * u * u * t)
                        + b * (3.0 * u * t * t)
                        + c * (t * t * t)
                }));
                at = c;
            }
            PathEl::QuadTo(..) => unreachable!("the builders only record cubics"),
            PathEl::Close => {
                line(at, start);
                at = start;
            }
        }
    }
    out.extend(curves);
    out
}

/// Twice the signed area of the sampled outline; positive is clockwise on screen.
fn winding_area(path: &Path) -> f64 {
    let s = samples(path);
    let n = s.len();
    (0..n)
        .map(|i| s[i].x * s[(i + 1) % n].y - s[(i + 1) % n].x * s[i].y)
        .sum()
}

#[test]
fn b1_rectangle_is_a_closed_clockwise_subpath() {
    let path = build(|q| q.add_rectangle(Rect::new(1, 2, 10, 20)));
    assert_points(
        &path,
        &[p(1.0, 2.0), p(11.0, 2.0), p(11.0, 22.0), p(1.0, 22.0)],
    );
    assert_eq!(path.as_view().verbs().last(), Some(&PathVerb::Close));
    assert!(winding_area(&path) > 0.0);
}

#[test]
fn b1_new_shapes_leave_an_open_subpath_open() {
    let path = build(|q| {
        q.move_to(-5.0, -5.0);
        q.line_to(-1.0, -1.0);
        q.add_rectangle(Rect::new(0.0, 0.0, 1.0, 1.0));
    });
    use PathVerb::{Close, LineTo, MoveTo};
    assert_eq!(
        path.as_view().verbs(),
        &[MoveTo, LineTo, MoveTo, LineTo, LineTo, LineTo, Close]
    );
}

#[test]
fn b1_quarter_circle_error_is_within_a_hundredth_of_a_percent() {
    let r = 1000.0_f32;
    for from in [0.0, 0.3, FRAC_PI_2, 4.0] {
        let path = build(|q| {
            q.add_centred_arc(p(0.0, 0.0), r, r, 0.0, from, from + FRAC_PI_2, true);
        });
        let worst = samples(&path)
            .iter()
            .map(|s| (s.x.hypot(s.y) - f64::from(r)).abs() / f64::from(r))
            .fold(0.0, f64::max);
        // The rustdoc promises 0.0005 %, plus f32 rounding.
        assert!(worst < 5e-6 + 2e-7, "{worst}");
        assert!(worst < 1e-4);
    }
}

#[test]
fn b1_ellipse_fits_its_rectangle_and_starts_at_twelve() {
    let path = build(|q| q.add_ellipse(Rect::new(10.0, 20.0, 40.0, 20.0)));
    assert_eq!(path.as_view().points()[0], p(30.0, 20.0));
    for s in samples(&path) {
        let (x, y) = ((s.x - 30.0) / 20.0, (s.y - 30.0) / 10.0);
        assert!((x.hypot(y) - 1.0).abs() < 1e-5);
    }
    assert!(winding_area(&path) > 0.0);
}

#[test]
fn b1_arc_angles_run_clockwise_from_twelve_oclock() {
    let area = Rect::new(-10.0_f32, -10.0, 20.0, 20.0);
    let ends = |from: f32, to: f32| {
        let path = build(|q| q.add_arc(area, from, to, true));
        let pts = path.as_view().points();
        let mid = samples(&path)[samples(&path).len() / 2].cast::<f32>();
        (pts[0], mid, pts[pts.len() - 1])
    };
    let (a, mid, b) = ends(0.0, FRAC_PI_2);
    assert!(near(a, p(0.0, -10.0)) && near(b, p(10.0, 0.0)) && mid.x > 0.0 && mid.y < 0.0);
    // The documented example: 9 o'clock to 3 o'clock via 12 o'clock.
    let (a, mid, b) = ends(1.5 * PI, 2.5 * PI);
    assert!(near(a, p(-10.0, 0.0)) && near(b, p(10.0, 0.0)) && mid.y < -9.0);
    // An end angle below the start runs anticlockwise.
    let (a, mid, b) = ends(0.0, -FRAC_PI_2);
    assert!(near(a, p(0.0, -10.0)) && near(b, p(-10.0, 0.0)) && mid.x < 0.0);
}

#[test]
fn b1_arc_continues_the_current_subpath_or_starts_a_new_one() {
    let arc = |new: bool| {
        build(|q| {
            q.move_to(0.0, 0.0);
            q.add_arc(Rect::new(10.0, 10.0, 4.0, 4.0), 0.0, 1.0, new);
        })
    };
    assert_eq!(arc(true).as_view().verbs()[1], PathVerb::MoveTo);
    assert_eq!(arc(false).as_view().verbs()[1], PathVerb::LineTo);
    assert_eq!(arc(false).as_view().points()[1], p(12.0, 10.0));
}

#[test]
fn b1_arc_joined_to_an_empty_path_starts_at_the_arc_syrp_choice() {
    let path = build(|q| q.add_arc(Rect::new(10.0, 10.0, 4.0, 4.0), 0.0, 1.0, false));
    assert_eq!(path.as_view().points()[0], p(12.0, 10.0));
    assert_eq!(path.as_view().verbs()[1], PathVerb::CubicTo);
}

#[test]
fn b1_centred_arc_rotates_the_ellipse_clockwise() {
    let path = build(|q| {
        q.add_centred_arc(p(5.0, 5.0), 10.0, 2.0, FRAC_PI_2, 0.0, FRAC_PI_2, true);
    });
    let pts = path.as_view().points();
    // 12 o'clock of the unrotated ellipse (5, 3) turns to 3 o'clock, its right end to 6 o'clock.
    assert!(near(pts[0], p(7.0, 5.0)), "{pts:?}");
    assert!(near(pts[pts.len() - 1], p(5.0, 15.0)), "{pts:?}");
}

#[test]
fn b1_huge_sweeps_stay_bounded_and_end_in_the_right_place_syrp_choice() {
    let area = Rect::new(-1.0, -1.0, 2.0, 2.0);
    let path = build(|q| q.add_arc(area, 0.0, 9.0 * TAU + FRAC_PI_2, true));
    let pts = path.as_view().points();
    assert!(near(pts[pts.len() - 1], p(1.0, 0.0)), "{pts:?}");
    let huge = build(|q| q.add_arc(area, 0.0, 1e30, true));
    assert!(huge.as_view().verbs().len() <= 17);
}

#[test]
fn b1_non_finite_angles_add_nothing_syrp_choice() {
    let area = Rect::new(0.0, 0.0, 2.0, 2.0);
    let path = build(|q| {
        q.add_arc(area, f32::NAN, 1.0, true);
        q.add_arc(area, 0.0, f32::INFINITY, true);
        q.add_pie_segment(area, 0.0, f32::NAN, 0.5);
        q.add_polygon(p(0.0, 0.0), 5, 1.0, f32::NAN);
        q.add_star(p(0.0, 0.0), 5, 1.0, 2.0, f32::INFINITY);
    });
    assert!(path.is_empty());
}

#[test]
fn b1_rounded_rectangle_is_uniform_and_clamped() {
    let r = Rect::new(0.0, 0.0, 30.0, 20.0);
    let path = build(|q| q.add_rounded_rectangle(r, 5.0));
    assert_eq!(path.as_view().points()[0], p(0.0, 5.0));
    for s in samples(&path) {
        // The distance to the rectangle inset by the radius is exactly the radius.
        let dx = (5.0 - s.x).max(s.x - 25.0).max(0.0);
        let dy = (5.0 - s.y).max(s.y - 15.0).max(0.0);
        assert!((dx.hypot(dy) - 5.0).abs() < 1e-4, "{s:?}");
    }
    assert!(winding_area(&path) > 0.0);
    // An oversized corner is limited to half of each side, which makes an ellipse.
    let huge = build(|q| q.add_rounded_rectangle(r, 100.0));
    for s in samples(&huge) {
        let (x, y) = ((s.x - 15.0) / 15.0, (s.y - 10.0) / 10.0);
        assert!((x.hypot(y) - 1.0).abs() < 1e-5);
    }
    let plain = build(|q| q.add_rectangle(r));
    for size in [0.0, -3.0, f32::NAN] {
        assert_eq!(build(|q| q.add_rounded_rectangle(r, size)), plain);
    }
}

#[test]
fn b1_rounded_rectangle_rounds_only_the_chosen_corners() {
    let r = Rect::new(0.0, 0.0, 30.0, 20.0);
    let all = [
        (RectCorners::TOP_LEFT, p(0.0, 0.0)),
        (RectCorners::TOP_RIGHT, p(30.0, 0.0)),
        (RectCorners::BOTTOM_LEFT, p(0.0, 20.0)),
        (RectCorners::BOTTOM_RIGHT, p(30.0, 20.0)),
    ];
    for (corner, _) in all {
        let path = build(|q| q.add_rounded_rectangle_corners(r, 6.0, 4.0, corner));
        let pts = path.as_view().points();
        for (other, at) in all {
            assert_eq!(pts.contains(&at), other != corner, "{corner:?} {other:?}");
        }
    }
    let path = build(|q| q.add_rounded_rectangle_corners(r, 6.0, 4.0, RectCorners::TOP_LEFT));
    assert_eq!(path.as_view().points()[0], p(0.0, 4.0));
    assert!(path.as_view().points().contains(&p(6.0, 0.0)));
}

#[test]
fn b1_pie_segment_is_a_closed_wedge_or_band() {
    let area = Rect::new(-10.0, -10.0, 20.0, 20.0);
    let wedge = build(|q| q.add_pie_segment(area, 0.0, FRAC_PI_2, 0.0));
    assert_eq!(wedge.as_view().verbs().last(), Some(&PathVerb::Close));
    assert_eq!(wedge.as_view().points().last(), Some(&p(0.0, 0.0)));
    let band = build(|q| q.add_pie_segment(area, 0.0, FRAC_PI_2, 0.5));
    let pts = band.as_view().points();
    assert!(near(pts[pts.len() - 1], p(0.0, -5.0)), "{pts:?}");
    assert!(pts.iter().any(|q| near(*q, p(5.0, 0.0))));
    for s in samples(&band) {
        let r = s.x.hypot(s.y);
        assert!((4.9999..=10.0001).contains(&r));
    }
}

#[test]
fn b1_full_pie_segment_has_no_seam_syrp_choice() {
    let area = Rect::new(-10.0, -10.0, 20.0, 20.0);
    let disc = build(|q| q.add_pie_segment(area, 0.0, TAU, 0.0));
    assert_eq!(disc, build(|q| q.add_ellipse(area)));
    let ring = build(|q| q.add_pie_segment(area, 0.0, TAU, 0.5));
    let moves = ring
        .as_view()
        .verbs()
        .iter()
        .filter(|v| **v == PathVerb::MoveTo)
        .count();
    assert_eq!(moves, 2);
    // The hole winds the other way, so it stays a hole under the non-zero rule.
    let s = winding_area(&ring);
    assert!((s / 2.0 - f64::from(PI) * 75.0).abs() < 1.0, "{s}");
}

#[test]
fn b1_triangle_and_quadrilateral_keep_the_given_order() {
    let tri = build(|q| q.add_triangle(p(0.0, 0.0), p(0.0, 5.0), p(5.0, 0.0)));
    assert_points(&tri, &[p(0.0, 0.0), p(0.0, 5.0), p(5.0, 0.0)]);
    let quad = build(|q| {
        q.add_quadrilateral(p(0.0, 0.0), p(1.0, 5.0), p(6.0, 6.0), p(5.0, 0.0));
    });
    assert_points(&quad, &[p(0.0, 0.0), p(1.0, 5.0), p(6.0, 6.0), p(5.0, 0.0)]);
    for path in [tri, quad] {
        assert_eq!(path.as_view().verbs().last(), Some(&PathVerb::Close));
    }
}

#[test]
fn b1_polygon_and_star_start_at_the_start_angle() {
    let square = build(|q| q.add_polygon(p(1.0, 1.0), 4, 2.0, 0.0));
    assert_points(
        &square,
        &[p(1.0, -1.0), p(3.0, 1.0), p(1.0, 3.0), p(-1.0, 1.0)],
    );
    let turned = build(|q| q.add_polygon(p(1.0, 1.0), 4, 2.0, FRAC_PI_2));
    assert!(near(turned.as_view().points()[0], p(3.0, 1.0)));
    let star = build(|q| q.add_star(p(0.0, 0.0), 2, 1.0, 3.0, 0.0));
    assert_points(
        &star,
        &[p(0.0, -3.0), p(1.0, 0.0), p(0.0, 3.0), p(-1.0, 0.0)],
    );
    let none = build(|q| {
        q.add_polygon(p(0.0, 0.0), 1, 1.0, 0.0);
        q.add_star(p(0.0, 0.0), 0, 1.0, 2.0, 0.0);
    });
    assert!(none.is_empty());
}

#[test]
fn b1_line_segment_is_a_rectangle_around_the_line() {
    let line = Line::new(p(0.0, 0.0), p(0.0, 10.0));
    let path = build(|q| q.add_line_segment(line, 4.0));
    assert_eq!(path.bounds(), Some(Rect::new(-2.0, 0.0, 4.0, 10.0)));
    assert!(winding_area(&path) > 0.0);
}

#[test]
fn b1_arrow_has_its_tip_at_the_end_of_the_line() {
    let line = Line::new(p(0.0, 0.0), p(20.0, 0.0));
    let path = build(|q| q.add_arrow(line, 2.0, 8.0, 5.0));
    assert_points(
        &path,
        &[
            p(0.0, -1.0),
            p(15.0, -1.0),
            p(15.0, -4.0),
            p(20.0, 0.0),
            p(15.0, 4.0),
            p(15.0, 1.0),
            p(0.0, 1.0),
        ],
    );
}

#[test]
fn b1_arrow_and_line_edge_cases_syrp_choice() {
    let line = Line::new(p(0.0, 0.0), p(20.0, 0.0));
    let long = build(|q| q.add_arrow(line, 2.0, 8.0, 50.0));
    assert_eq!(long.bounds().unwrap().x(), 0.0);
    let point = Line::new(p(3.0, 3.0), p(3.0, 3.0));
    let none = build(|q| {
        q.add_arrow(point, 1.0, 2.0, 2.0);
        q.add_line_segment(point, 1.0);
    });
    assert!(none.is_empty());
}

#[test]
fn b1_add_path_transforms_and_keeps_the_fill_rule() {
    let mut src = build(|q| {
        q.move_to(1.0, 2.0);
        q.quad_to(3.0, 4.0, 5.0, 6.0);
        q.cubic_to(0.0, 1.0, 2.0, 3.0, 4.0, 5.0);
        q.close();
        q.move_to(9.0, 9.0);
        q.line_to(8.0, 8.0);
    });
    src.set_fill_rule(FillRule::EvenOdd);
    let mut dst = build(|q| q.line_to(1.0, 1.0));
    dst.add_path(&src, &AffineTransform::scale(2.0, 3.0));
    let (view, from) = (dst.as_view(), src.as_view());
    assert_eq!(view.verbs()[2..], *from.verbs());
    for (a, b) in view.points()[2..].iter().zip(from.points()) {
        assert_eq!(*a, p(b.x * 2.0, b.y * 3.0));
    }
    assert_eq!(view.fill_rule(), FillRule::NonZero);
}

proptest! {
    #[test]
    fn b1_arc_samples_lie_on_the_ellipse(
        rx in 0.5_f32..500.0, ry in 0.5_f32..500.0, rot in -7.0_f32..7.0,
        from in -10.0_f32..10.0, sweep in -10.0_f32..10.0,
    ) {
        let path = build(|q| q.add_centred_arc(p(0.0, 0.0), rx, ry, rot, from, from + sweep, true));
        let back = AffineTransform::rotation(-f64::from(rot))
            .followed_by(&AffineTransform::scale(1.0 / f64::from(rx), 1.0 / f64::from(ry)));
        // f32 rounding of the larger radius shows up relative to the smaller one.
        let slack = 1e-5 + 1e-6 * f64::from(rx.max(ry) / rx.min(ry));
        for s in samples(&path) {
            let u = back.transform_point(s);
            prop_assert!((u.x.hypot(u.y) - 1.0).abs() < slack);
        }
    }
}
