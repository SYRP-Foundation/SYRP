// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-3.1-01 B2: transforms, flattening, measuring, hit tests and derived paths.

use std::f32::consts::{PI, TAU};

use proptest::prelude::*;
use syrp_geom::{AffineTransform, Justification, Line, Point, Rect};
use syrp_gfx::{PathExt, PathQuery, TOLERANCE_FOR_MEASUREMENT, TOLERANCE_FOR_TESTING};
use syrp_gfx_api::{Brush, Colour, DisplayList, FillRule, Op, Path, PathVerb};

const ID: AffineTransform = AffineTransform::IDENTITY;

fn p(x: f32, y: f32) -> Point<f32> {
    Point::new(x, y)
}

fn build(f: impl FnOnce(&mut Path)) -> Path {
    let mut path = Path::new();
    f(&mut path);
    path
}

fn circle(r: f32) -> Path {
    build(|q| q.add_ellipse(Rect::new(-r, -r, 2.0 * r, 2.0 * r)))
}

fn near(a: Point<f32>, b: Point<f32>, by: f64) -> bool {
    a.distance_from(b) <= by
}

#[test]
fn b2_flatten_reports_position_closing_and_last_segments() {
    let path = build(|q| {
        q.move_to(9.0, 9.0); // only a start: no segments
        q.move_to(0.0, 0.0);
        q.line_to(4.0, 0.0);
        q.line_to(4.0, 4.0);
        q.close();
        q.move_to(1.0, 1.0);
        q.line_to(2.0, 1.0);
    });
    let got: Vec<_> = path
        .flatten(&ID, 0.1)
        .map(|s| {
            (
                s.index_in_sub_path(),
                s.closes_sub_path(),
                s.is_last_in_sub_path(),
            )
        })
        .collect();
    let want = [
        (0, false, false),
        (1, false, false),
        (2, true, true),
        (0, false, true),
    ];
    assert_eq!(got, want);
    let closed_on_start = build(|q| {
        q.line_to(4.0, 0.0);
        q.line_to(0.0, 0.0);
        q.close();
    });
    let last = closed_on_start.flatten(&ID, 0.1).last().unwrap();
    assert!(last.closes_sub_path() && last.line().length() == 0.0);
}

#[test]
fn b2_flatten_stays_within_tolerance_after_the_transform() {
    let path = circle(10.0);
    let t = AffineTransform::scale(20.0, 20.0);
    for tolerance in [5.0_f32, 0.5, 0.05] {
        let lines: Vec<_> = path.flatten(&t, tolerance).collect();
        for s in &lines {
            let mid = s.line().point_along_proportionally(0.5);
            let sagitta = 200.0 - f64::from(mid.x).hypot(f64::from(mid.y));
            assert!(sagitta <= f64::from(tolerance), "{sagitta} for {tolerance}");
        }
        // Not wastefully fine either: the ideal circle needs pi / sqrt(2 tol / r) chords.
        let ideal = f64::from(PI) / (2.0 * f64::from(tolerance) / 200.0).sqrt();
        assert!((lines.len() as f64) < 2.0 * ideal + 9.0, "{}", lines.len());
    }
}

#[test]
fn b2_flatten_survives_bad_tolerances_and_coordinates() {
    let path = circle(10.0);
    let default = path.flatten(&ID, TOLERANCE_FOR_MEASUREMENT).count();
    for bad in [0.0, -1.0, f32::NAN] {
        assert_eq!(path.flatten(&ID, bad).count(), default);
    }
    let wild = build(|q| q.cubic_to(f32::NAN, 0.0, 1.0, f32::INFINITY, 1e38, -1e38));
    assert!(wild.flatten(&ID, 1e-30).count() <= 16_384);
    assert!(!wild.contains(p(0.0, 0.0), 0.1));
}

#[test]
fn b2_length_of_a_circle_is_within_tolerance() {
    for r in [0.5_f32, 10.0, 333.0, 5000.0] {
        for tolerance in [0.02_f32, 0.1, 1.0] {
            let error = (circle(r).length_with(&ID, tolerance) - TAU * r).abs();
            // The recorded cubics are themselves up to 4.2e-6 of the radius outside the circle.
            assert!(
                error <= tolerance + r * 3e-5,
                "{error} for {r}, {tolerance}"
            );
        }
    }
}

#[test]
fn b2_point_along_walks_every_subpath_and_clamps() {
    let path = build(|q| {
        q.line_to(10.0, 0.0);
        q.move_to(0.0, 5.0);
        q.line_to(0.0, 15.0);
    });
    assert_eq!(path.length(), 20.0);
    assert_eq!(path.point_along(-1.0), Some(p(0.0, 0.0)));
    assert_eq!(path.point_along(f32::NAN), Some(p(0.0, 0.0)));
    assert_eq!(path.point_along(14.0), Some(p(0.0, 9.0)));
    assert_eq!(path.point_along(1e9), Some(p(0.0, 15.0)));
    assert_eq!(Path::new().point_along(1.0), None);
}

#[test]
fn b2_nearest_point_gives_the_point_and_its_distance_along() {
    let path = circle(10.0);
    let n = path.nearest_point(p(50.0, 0.0)).unwrap();
    assert!(near(n.point(), p(10.0, 0.0), 0.1));
    assert!((n.distance_along() - 5.0 * PI).abs() < 0.1);
    assert!(near(
        path.point_along(n.distance_along()).unwrap(),
        n.point(),
        1e-3
    ));
    assert_eq!(Path::new().nearest_point(p(0.0, 0.0)), None);
    let dot = build(|q| q.move_to(3.0, 4.0));
    assert_eq!(dot.nearest_point(p(0.0, 0.0)).unwrap().point(), p(3.0, 4.0));
}

#[test]
fn b2_contains_follows_the_fill_rule_and_closes_open_subpaths() {
    let mut path = circle(10.0);
    path.add_ellipse(Rect::new(-5.0, -5.0, 10.0, 10.0));
    assert!(path.contains(p(0.0, 0.0), TOLERANCE_FOR_TESTING));
    path.set_fill_rule(FillRule::EvenOdd);
    assert!(!path.contains(p(0.0, 0.0), TOLERANCE_FOR_TESTING));
    assert!(path.contains(p(7.5, 0.0), TOLERANCE_FOR_TESTING));
    let open = build(|q| {
        q.line_to(10.0, 0.0);
        q.line_to(10.0, 10.0);
    });
    assert!(open.contains(p(8.0, 4.0), TOLERANCE_FOR_TESTING));
}

#[test]
fn b2_intersects_line_ignores_inside_and_open_ends() {
    let c = circle(10.0);
    let line = |a, b| Line::new(a, b);
    assert!(c.intersects_line(line(p(0.0, 0.0), p(20.0, 1.0)), 0.1));
    assert!(!c.intersects_line(line(p(-5.0, 0.0), p(5.0, 1.0)), 0.1));
    let open = build(|q| {
        q.line_to(10.0, 0.0);
        q.line_to(10.0, 10.0);
    });
    assert!(!open.intersects_line(line(p(0.0, 5.0), p(6.0, 5.0)), 0.1));
}

#[test]
fn b2_clip_line_trims_only_the_ends_syrp_choice() {
    let square = build(|q| q.add_rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)));
    let through = Line::new(p(-5.0, 5.0), p(15.0, 5.0));
    let inside = square.clip_line_to_fill(through, false).unwrap();
    assert!(near(inside.start, p(0.0, 5.0), 1e-5) && near(inside.end, p(10.0, 5.0), 1e-5));
    // Keeping the outside would need two pieces, so the line is left whole.
    assert_eq!(square.clip_line_to_fill(through, true), Some(through));
    let far = Line::new(p(20.0, 20.0), p(30.0, 21.0));
    assert_eq!(square.clip_line_to_fill(far, false), None);
    assert_eq!(square.clip_line_to_fill(far, true), Some(far));
}

#[test]
fn b2_tight_bounds_use_curve_extremes() {
    let t = AffineTransform::rotation(0.7);
    let b = circle(10.0).transformed(&t).tight_bounds().unwrap();
    for (got, want) in [
        (b.x(), -10.0),
        (b.y(), -10.0),
        (b.right(), 10.0),
        (b.bottom(), 10.0),
    ] {
        assert!((got - want).abs() < 1e-3, "{b:?}");
    }
    // An S-shaped cubic with an extreme on each side.
    let s = build(|q| q.cubic_to(0.0, 30.0, 10.0, -30.0, 10.0, 0.0));
    let b = s.tight_bounds().unwrap();
    // y(t) = 90 t (1 - t) (1 - 2 t) peaks at t = 1/2 +- 1/sqrt(12).
    let peak = 90.0 / (6.0 * 3.0_f32.sqrt());
    assert!(
        (b.y() + peak).abs() < 1e-3 && (b.bottom() - peak).abs() < 1e-3,
        "{b:?}"
    );
    assert_eq!(Path::new().tight_bounds(), None);
}

#[test]
fn b2_scale_to_fit_preserves_or_stretches() {
    let mut path = build(|q| q.add_rectangle(Rect::new(3.0, 4.0, 10.0, 20.0)));
    let area = Rect::new(100.0, 100.0, 40.0, 40.0);
    let left = path.transform_to_scale_to_fit(area, true, Justification::LEFT);
    assert_eq!(path.bounds_transformed(&left).unwrap().x(), 100.0);
    let mut kept = path.clone();
    kept.scale_to_fit(area, true);
    assert_eq!(kept.bounds(), Some(Rect::new(110.0, 100.0, 20.0, 40.0)));
    path.scale_to_fit(area, false);
    assert_eq!(path.bounds(), Some(area));
    // A flat path has no height to scale by.
    let mut flat = build(|q| q.line_to(10.0, 0.0));
    flat.scale_to_fit(area, true);
    assert_eq!(flat.bounds(), Some(Rect::new(100.0, 120.0, 40.0, 0.0)));
}

#[test]
fn b2_rounded_corners_touch_only_corners_between_lines() {
    let path = build(|q| {
        q.move_to(0.0, 0.0);
        q.line_to(20.0, 0.0);
        q.line_to(20.0, 20.0);
        q.quad_to(10.0, 30.0, 0.0, 20.0);
    });
    let round = path.with_rounded_corners(5.0);
    let pts = round.as_view().points();
    assert!(!pts.contains(&p(20.0, 0.0)), "{pts:?}");
    for kept in [p(0.0, 0.0), p(20.0, 20.0), p(0.0, 20.0)] {
        assert!(pts.contains(&kept), "{kept:?}");
    }
    let gap = round.nearest_point(p(20.0, 0.0)).unwrap().point();
    let want = 5.0 * (2.0_f64.sqrt() - 1.0);
    assert!((gap.distance_from(p(20.0, 0.0)) - want).abs() < 0.05);
    // The radius shrinks to half of the short side.
    let slim = build(|q| q.add_rectangle(Rect::new(0.0, 0.0, 30.0, 4.0)));
    let pill = build(|q| q.add_rounded_rectangle(Rect::new(0.0, 0.0, 30.0, 4.0), 2.0));
    let (a, b) = (slim.with_rounded_corners(50.0), pill);
    for (a, b) in a.as_view().points().iter().zip(b.as_view().points()) {
        assert!(near(*a, *b, 1e-4));
    }
    assert_eq!(slim.with_rounded_corners(f32::NAN).bounds(), slim.bounds());
}

#[test]
fn b2_reversed_runs_the_same_outline_backwards() {
    let path = build(|q| {
        q.move_to(0.0, 0.0);
        q.line_to(5.0, 0.0);
        q.cubic_to(6.0, 0.0, 7.0, 1.0, 7.0, 5.0);
        q.move_to(20.0, 20.0);
        q.line_to(30.0, 20.0);
        q.line_to(30.0, 30.0);
        q.close();
    });
    let back = path.reversed();
    let want = [
        p(20.0, 20.0),
        p(30.0, 30.0),
        p(30.0, 20.0),
        p(7.0, 5.0),
        p(7.0, 1.0),
        p(6.0, 0.0),
        p(5.0, 0.0),
        p(0.0, 0.0),
    ];
    assert_eq!(back.as_view().points(), &want);
    assert_eq!(back.as_view().verbs()[3], PathVerb::Close);
    assert_eq!(back.reversed(), path);
}

#[test]
fn b2_queries_work_on_a_path_read_back_from_a_display_list() {
    let mut list = DisplayList::new();
    list.fill_path(&circle(10.0), &Brush::solid(Colour::BLACK));
    let Some(Op::FillPath { path, .. }) = list.get(0) else {
        panic!("expected a filled path");
    };
    assert!(path.contains(p(0.0, 0.0), 0.1));
    assert_eq!(path.length(), circle(10.0).length());
}

/// Any mix of lines and curves, open or closed.
fn any_path() -> impl Strategy<Value = Path> {
    let c = || -50.0_f32..50.0;
    let verb = (0..5_u8, [c(), c(), c(), c(), c(), c()]);
    (prop::collection::vec(verb, 1..12), any::<bool>()).prop_map(|(verbs, odd)| {
        build(|q| {
            q.set_fill_rule(if odd {
                FillRule::EvenOdd
            } else {
                FillRule::NonZero
            });
            for (kind, [a, b, c, d, e, f]) in verbs {
                match kind {
                    0 => q.move_to(a, b),
                    1 => q.line_to(a, b),
                    2 => q.quad_to(a, b, c, d),
                    3 => q.cubic_to(a, b, c, d, e, f),
                    _ => q.close(),
                }
            }
        })
    })
}

fn any_transform() -> impl Strategy<Value = AffineTransform> {
    let c = || -3.0_f64..3.0;
    [c(), c(), c(), c(), c(), c()]
        .prop_map(|[a, b, c, d, e, f]| AffineTransform::new(a, b, c, d, e, f))
}

proptest! {
    /// The winding number again, this time from the angles the outline turns through.
    #[test]
    fn b2_contains_agrees_with_an_angle_winding_count(
        path in any_path(), x in -50.0_f32..50.0, y in -50.0_f32..50.0,
    ) {
        let mut edges = Vec::new();
        let mut start = p(0.0, 0.0);
        for s in path.flatten(&ID, 0.1) {
            if s.index_in_sub_path() == 0 {
                start = s.start();
            }
            edges.push((s.start(), s.end()));
            if s.is_last_in_sub_path() {
                edges.push((s.end(), start));
            }
        }
        let (px, py) = (f64::from(x), f64::from(y));
        let mut turned = 0.0;
        for (a, b) in edges {
            let (ax, ay) = (f64::from(a.x) - px, f64::from(a.y) - py);
            let (bx, by) = (f64::from(b.x) - px, f64::from(b.y) - py);
            turned += (ax * by - ay * bx).atan2(ax * bx + ay * by);
        }
        let winding = turned / std::f64::consts::TAU;
        // A point on an edge has no whole winding number.
        prop_assume!((winding - winding.round()).abs() < 1e-6);
        let winding = winding.round() as i64;
        let want = match path.as_view().fill_rule() {
            FillRule::NonZero => winding != 0,
            FillRule::EvenOdd => winding % 2 != 0,
        };
        prop_assert_eq!(path.contains(p(x, y), 0.1), want);
    }

    #[test]
    fn b2_transforms_compose(path in any_path(), a in any_transform(), b in any_transform()) {
        let two = path.transformed(&a).transformed(&b);
        let one = path.transformed(&a.followed_by(&b));
        prop_assert_eq!(one.as_view().verbs(), two.as_view().verbs());
        for (m, n) in one.as_view().points().iter().zip(two.as_view().points()) {
            prop_assert!(near(*m, *n, 1e-3), "{:?} {:?}", m, n);
        }
    }

    #[test]
    fn b2_tight_bounds_hold_the_outline_inside_the_point_bounds(path in any_path()) {
        let tight = path.tight_bounds().map(|b| b.expanded(1e-3, 1e-3));
        let Some(tight) = tight else { return Ok(()) };
        prop_assert!(path.bounds().unwrap().expanded(2e-3, 2e-3).contains(&tight));
        for s in path.flatten(&ID, 0.1) {
            prop_assert!(tight.contains_point(s.start()) && tight.contains_point(s.end()));
        }
    }

    #[test]
    fn b2_reversing_keeps_length_and_filling(
        path in any_path(), x in -50.0_f32..50.0, y in -50.0_f32..50.0,
    ) {
        let back = path.reversed();
        prop_assert!((back.length() - path.length()).abs() < 1e-2);
        let n = path.nearest_point(p(x, y));
        prop_assume!(n.is_some_and(|n| n.point().distance_from(p(x, y)) > 0.1));
        prop_assert_eq!(back.contains(p(x, y), 0.1), path.contains(p(x, y), 0.1));
    }
}
