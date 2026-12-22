// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-3.1-01 B3: the outline of a stroke, checked against analytic shapes.

use proptest::prelude::*;
use syrp_geom::{AffineTransform, Point, Rect};
use syrp_gfx::{PathExt, PathQuery, stroke_to_path};
use syrp_gfx_api::{Cap, Join, Path, Stroke};

const ID: AffineTransform = AffineTransform::IDENTITY;
/// Master plan section 9.4: the largest distance between two outlines, in device pixels.
const HAUSDORFF_LIMIT: f64 = 0.25;

fn p(x: f32, y: f32) -> Point<f32> {
    Point::new(x, y)
}

fn build(f: impl FnOnce(&mut Path)) -> Path {
    let mut path = Path::new();
    f(&mut path);
    path
}

fn polyline(points: &[(f32, f32)], closed: bool) -> Path {
    build(|q| {
        q.move_to(points[0].0, points[0].1);
        for (x, y) in &points[1..] {
            q.line_to(*x, *y);
        }
        if closed {
            q.close();
        }
    })
}

/// The larger of the two one-sided distances between the outlines, sampled finely.
fn hausdorff(a: &Path, b: &Path) -> f64 {
    let one_way = |from: &Path, to: &Path| {
        let lines: Vec<_> = to.flatten(&ID, 0.002).map(|s| s.line()).collect();
        let mut worst = 0.0_f64;
        for s in from.flatten(&ID, 0.002) {
            let steps = (s.line().length() / 0.5).ceil().max(1.0) as u32;
            for i in 0..=steps {
                let q = s
                    .line()
                    .point_along_proportionally(f64::from(i) / f64::from(steps));
                let near = lines.iter().map(|l| distance_to_line(q, l.start, l.end));
                worst = worst.max(near.fold(f64::INFINITY, f64::min));
            }
        }
        worst
    };
    one_way(a, b).max(one_way(b, a))
}

fn distance_to_line(q: Point<f32>, a: Point<f32>, b: Point<f32>) -> f64 {
    let (q, a, b): (Point<f64>, Point<f64>, Point<f64>) = (q.cast(), a.cast(), b.cast());
    let (d, to) = (b - a, q - a);
    let len2 = d.x * d.x + d.y * d.y;
    let t = if len2 > 0.0 {
        ((d.x * to.x + d.y * to.y) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (a + d * t).distance_from(q)
}

/// Strokes at 1x and 2x and compares with the wanted outline at that scale. The width scales by
/// hand because the transform only moves the source points.
fn assert_outline(path: &Path, stroke: impl Fn(f32) -> Stroke, want: &Path) {
    for scale in [1.0_f32, 2.0] {
        let t = AffineTransform::scale(scale.into(), scale.into());
        let got = stroke_to_path(path, &stroke(scale), &t, 0.1);
        let d = hausdorff(&got, &want.transformed(&t));
        assert!(
            d <= HAUSDORFF_LIMIT,
            "{d} apart at {scale}x: {:?}",
            got.as_view().points()
        );
    }
}

#[test]
fn b3_stroked_rectangle_has_the_analytic_outline_for_every_join() {
    let path = build(|q| q.add_rectangle(Rect::new(10.0, 10.0, 40.0, 30.0)));
    let inner = Rect::new(13.0, 13.0, 34.0, 24.0);
    let outer = Rect::new(7.0, 7.0, 46.0, 36.0);
    let want = |f: fn(&mut Path, Rect<f32>)| {
        build(|q| {
            f(q, outer);
            q.add_rectangle(inner);
        })
    };
    let miter = want(|q, r| q.add_rectangle(r));
    assert_outline(&path, |s| Stroke::new(6.0 * s), &miter);
    let round = want(|q, r| q.add_rounded_rectangle(r, 3.0));
    assert_outline(
        &path,
        |s| Stroke::new(6.0 * s).with_join(Join::Round),
        &round,
    );
    let bevel = want(|q, _| {
        let cut = [(10.0, 7.0), (50.0, 7.0), (53.0, 10.0), (53.0, 40.0)];
        let rest = [(50.0, 43.0), (10.0, 43.0), (7.0, 40.0), (7.0, 10.0)];
        q.add_path(&polyline(&[cut, rest].concat(), true), &ID);
    });
    assert_outline(
        &path,
        |s| Stroke::new(6.0 * s).with_join(Join::Bevel),
        &bevel,
    );
}

#[test]
fn b3_stroked_circle_is_a_ring_or_a_disc() {
    let circle = |r: f32| Rect::new(50.0 - r, 50.0 - r, 2.0 * r, 2.0 * r);
    for join in [Join::Miter, Join::Round, Join::Bevel] {
        let path = build(|q| q.add_ellipse(circle(30.0)));
        let ring = build(|q| {
            q.add_ellipse(circle(35.0));
            q.add_ellipse(circle(25.0));
        });
        assert_outline(&path, |s| Stroke::new(10.0 * s).with_join(join), &ring);
        // A stroke wider than the circle leaves no hole.
        let small = build(|q| q.add_ellipse(circle(3.0)));
        let disc = stroke_to_path(&small, &Stroke::new(20.0).with_join(join), &ID, 0.1);
        for r in [0.0, 1.0, 5.0, 12.7] {
            assert!(disc.contains(p(50.0 + r, 50.0), 0.01), "{join:?} {r}");
        }
        assert!(!disc.contains(p(63.3, 50.0), 0.01));
    }
}

#[test]
fn b3_stroked_polyline_has_the_analytic_outline_for_every_cap() {
    let path = polyline(&[(10.0, 10.0), (50.0, 10.0), (50.0, 40.0)], false);
    let shape = |points: &[(f32, f32)]| polyline(points, true);
    let butt = [
        (10.0, 6.0),
        (54.0, 6.0),
        (54.0, 40.0),
        (46.0, 40.0),
        (46.0, 14.0),
        (10.0, 14.0),
    ];
    assert_outline(&path, |s| Stroke::new(8.0 * s), &shape(&butt));
    let square = [
        (6.0, 6.0),
        (54.0, 6.0),
        (54.0, 44.0),
        (46.0, 44.0),
        (46.0, 14.0),
        (6.0, 14.0),
    ];
    assert_outline(
        &path,
        |s| Stroke::new(8.0 * s).with_cap(Cap::Square),
        &shape(&square),
    );
    let round = build(|q| {
        use std::f32::consts::{FRAC_PI_2, PI};
        q.move_to(54.0, 6.0);
        q.add_centred_arc(
            p(50.0, 40.0),
            4.0,
            4.0,
            0.0,
            FRAC_PI_2,
            3.0 * FRAC_PI_2,
            false,
        );
        q.line_to(46.0, 14.0);
        q.add_centred_arc(p(10.0, 10.0), 4.0, 4.0, 0.0, PI, 2.0 * PI, false);
        q.close();
    });
    assert_outline(&path, |s| Stroke::new(8.0 * s).with_cap(Cap::Round), &round);
}

#[test]
fn b3_miter_falls_back_to_bevel_beyond_the_limit() {
    // Two sides at 60 degrees: the mitre is 1 / sin(30 degrees) = 2 times the width.
    let path = polyline(&[(0.0, 0.0), (20.0, 0.0), (10.0, 17.320508)], false);
    let with_limit = |m| stroke_to_path(&path, &Stroke::new(4.0).with_miter_limit(m), &ID, 0.1);
    assert!((with_limit(2.01).tight_bounds().unwrap().right() - 23.4641).abs() < 1e-3);
    assert!(with_limit(2.01).contains(p(23.3, -1.9), 0.01));
    assert!((with_limit(1.99).tight_bounds().unwrap().right() - 21.73205).abs() < 1e-3);
}

#[test]
fn b3_caps_and_corners_use_the_true_direction_of_a_curve() {
    // A quarter circle whose flattened first line is visibly off its tangent.
    let r = 20.0;
    let path = build(|q| {
        q.add_centred_arc(
            p(0.0, 0.0),
            r,
            r,
            0.0,
            0.0,
            std::f32::consts::FRAC_PI_2,
            true,
        );
        q.line_to(40.0, 0.0);
    });
    let got = stroke_to_path(&path, &Stroke::new(20.0), &ID, 0.2);
    let pts = got.as_view().points();
    // The butt cap stands straight up at x = 0.
    for want in [p(0.0, -30.0), p(0.0, -10.0)] {
        assert!(
            pts.iter().any(|q| q.distance_from(want) < 1e-3),
            "{want:?} in {pts:?}"
        );
    }
}

#[test]
fn b3_zero_length_subpaths_draw_dots_with_round_and_square_caps() {
    let dots = [
        build(|q| {
            q.move_to(5.0, 5.0);
            q.line_to(5.0, 5.0);
        }),
        build(|q| {
            q.move_to(5.0, 5.0);
            q.close();
        }),
        build(|q| {
            q.move_to(5.0, 5.0);
            q.cubic_to(5.0, 5.0, 5.0, 5.0, 5.0, 5.0);
        }),
    ];
    for dot in &dots {
        let draw = |cap| stroke_to_path(dot, &Stroke::new(4.0).with_cap(cap), &ID, 0.1);
        assert!(draw(Cap::Butt).is_empty());
        assert_eq!(
            draw(Cap::Square),
            build(|q| q.add_rectangle(Rect::new(3.0, 3.0, 4.0, 4.0)))
        );
        let circle = build(|q| q.add_ellipse(Rect::new(3.0, 3.0, 4.0, 4.0)));
        assert!(hausdorff(&draw(Cap::Round), &circle) < 0.01);
    }
    let start_only = build(|q| q.move_to(5.0, 5.0));
    assert!(
        stroke_to_path(
            &start_only,
            &Stroke::new(4.0).with_cap(Cap::Round),
            &ID,
            0.1
        )
        .is_empty()
    );
}

#[test]
fn b3_zero_length_segments_inside_a_subpath_change_nothing() {
    let plain = polyline(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)], false);
    let repeated = polyline(
        &[
            (0.0, 0.0),
            (0.0, 0.0),
            (10.0, 0.0),
            (10.0, 0.0),
            (10.0, 10.0),
            (10.0, 10.0),
        ],
        false,
    );
    let stroke = Stroke::new(3.0);
    let outline = |path| stroke_to_path(path, &stroke, &ID, 0.1);
    assert_eq!(outline(&plain), outline(&repeated));
}

#[test]
fn b3_a_cusp_is_rounded_syrp_choice() {
    // The two controls cross over, which gives a cusp at (50, 75).
    let path = build(|q| {
        q.move_to(0.0, 0.0);
        q.cubic_to(100.0, 100.0, 0.0, 100.0, 100.0, 0.0);
    });
    for join in [Join::Miter, Join::Bevel] {
        let got = stroke_to_path(&path, &Stroke::new(10.0).with_join(join), &ID, 0.05);
        assert!((got.tight_bounds().unwrap().bottom() - 80.0).abs() < 0.1);
        assert!(got.contains(p(50.0, 79.5), 0.01));
    }
}

#[test]
fn b3_the_transform_moves_points_but_not_the_width() {
    let path = polyline(&[(0.0, 0.0), (10.0, 0.0)], false);
    let got = stroke_to_path(
        &path,
        &Stroke::new(2.0),
        &AffineTransform::scale(5.0, 5.0),
        0.1,
    );
    assert_eq!(got.bounds(), Some(Rect::new(0.0, -1.0, 50.0, 2.0)));
}

#[test]
fn b3_unusable_widths_and_points_draw_nothing_or_stay_finite() {
    let path = polyline(&[(0.0, 0.0), (10.0, 0.0)], false);
    for width in [0.0, -2.0, f32::NAN, f32::INFINITY] {
        assert!(stroke_to_path(&path, &Stroke::new(width), &ID, 0.1).is_empty());
    }
    let broken = polyline(
        &[(0.0, 0.0), (f32::NAN, 0.0), (10.0, 0.0), (20.0, 0.0)],
        false,
    );
    let got = stroke_to_path(&broken, &Stroke::new(2.0), &ID, 0.1);
    assert!(
        got.as_view()
            .points()
            .iter()
            .all(|q| q.x.is_finite() && q.y.is_finite())
    );
}

/// Whether `q` is covered by the stroke of a polyline, straight from the definitions: a
/// rectangle per line, a triangle (and a mitre kite) per join, and square caps.
fn covered(points: &[Point<f64>], closed: bool, h: f64, stroke: &Stroke, q: Point<f64>) -> bool {
    let dot = |a: Point<f64>, b: Point<f64>| a.x * b.x + a.y * b.y;
    let n = points.len();
    let count = if closed { n } else { n - 1 };
    let dir = |i: usize| {
        let d = points[(i + 1) % n] - points[i];
        d * (1.0 / dot(d, d).sqrt())
    };
    let square = stroke.as_view().cap() == Cap::Square && !closed;
    for i in 0..count {
        let (d, to) = (dir(i), q - points[i]);
        let len = points[i].distance_from(points[(i + 1) % n]);
        let from = if square && i == 0 { -h } else { 0.0 };
        let until = if square && i + 1 == count {
            len + h
        } else {
            len
        };
        let (along, across) = (dot(to, d), to.y * d.x - to.x * d.y);
        if across.abs() <= h && (from..=until).contains(&along) {
            return true;
        }
    }
    let joins = if closed { 0..count } else { 1..count };
    joins.into_iter().any(|i| {
        let (a, b) = (dir((i + n - 1) % n), dir(i));
        let to = q - points[i];
        // Beyond the end of one line, before the start of the other, on the outer side.
        if dot(to, a) < 0.0 || dot(to, b) > 0.0 {
            return false;
        }
        let side = if a.x * b.y - a.y * b.x >= 0.0 {
            1.0
        } else {
            -1.0
        };
        let (na, nb) = (Point::new(a.y, -a.x) * side, Point::new(b.y, -b.x) * side);
        let half_cos = ((1.0 + dot(a, b)) * 0.5).max(0.0).sqrt();
        let limit = f64::from(stroke.as_view().miter_limit());
        match stroke.as_view().join() {
            Join::Round => to.x.hypot(to.y) <= h,
            Join::Miter if 1.0 / half_cos <= limit => dot(to, na) <= h && dot(to, nb) <= h,
            _ => dot(to, na + nb) <= h * 2.0 * half_cos * half_cos,
        }
    })
}

fn any_stroke() -> impl Strategy<Value = Stroke> {
    let join = prop::sample::select(vec![Join::Miter, Join::Round, Join::Bevel]);
    let cap = prop::sample::select(vec![Cap::Butt, Cap::Square]);
    (1.0_f32..40.0, join, cap)
        .prop_map(|(w, join, cap)| Stroke::new(w).with_join(join).with_cap(cap))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    /// Filling the outline covers exactly the rectangles, joins and caps, with no holes where
    /// pieces overlap.
    #[test]
    fn b3_filled_outline_is_the_union_of_its_pieces(
        points in prop::collection::vec((0.0_f32..60.0, 0.0_f32..60.0), 3..8),
        closed in any::<bool>(),
        stroke in any_stroke(),
        probes in prop::collection::vec((-20.0_f32..80.0, -20.0_f32..80.0), 40),
    ) {
        let outline = stroke_to_path(&polyline(&points, closed), &stroke, &ID, 0.02);
        let wide: Vec<Point<f64>> =
            points.iter().map(|(x, y)| Point::new((*x).into(), (*y).into())).collect();
        prop_assume!(wide.windows(2).all(|w| w[0].distance_from(w[1]) > 0.01));
        let h = f64::from(stroke.as_view().width()) * 0.5;
        for (x, y) in probes {
            let q = p(x, y);
            // Skip points too close to an edge of either shape to call.
            if outline.nearest_point(q).unwrap().point().distance_from(q) > 0.05 {
                let want = covered(&wide, closed, h, &stroke, q.cast());
                prop_assert_eq!(outline.contains(q, 0.01), want, "{:?}", q);
            }
        }
    }

    /// With round joins and caps a point is covered when it is within half a width of the path,
    /// for curves too.
    #[test]
    fn b3_round_stroke_covers_everything_within_half_its_width(
        c in prop::collection::vec(0.0_f32..60.0, 14),
        width in 1.0_f32..40.0,
        closed in any::<bool>(),
        probes in prop::collection::vec((-20.0_f32..80.0, -20.0_f32..80.0), 40),
    ) {
        let path = build(|q| {
            q.move_to(c[0], c[1]);
            q.cubic_to(c[2], c[3], c[4], c[5], c[6], c[7]);
            q.quad_to(c[8], c[9], c[10], c[11]);
            q.line_to(c[12], c[13]);
            if closed {
                q.close();
            }
        });
        let stroke = Stroke::new(width).with_join(Join::Round).with_cap(Cap::Round);
        let outline = stroke_to_path(&path, &stroke, &ID, 0.1);
        for (x, y) in probes {
            let q = p(x, y);
            let near = path.nearest_point_with(q, &ID, 0.01).unwrap().point();
            let gap = near.distance_from(q) - f64::from(width) * 0.5;
            if gap.abs() > 0.12 {
                prop_assert_eq!(outline.contains(q, 0.01), gap < 0.0, "{:?} gap {}", q, gap);
            }
        }
    }
}
