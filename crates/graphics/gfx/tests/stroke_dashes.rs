// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-3.1-01 B3: dashes and arrowheads.

use proptest::prelude::*;
use syrp_geom::{AffineTransform, Point, Rect};
use syrp_gfx::{Arrowhead, PathExt, PathQuery, dashed, stroke_to_path, stroke_with_arrowheads};
use syrp_gfx_api::{Cap, Path, PathVerb, Stroke};

const ID: AffineTransform = AffineTransform::IDENTITY;

fn p(x: f32, y: f32) -> Point<f32> {
    Point::new(x, y)
}

fn build(f: impl FnOnce(&mut Path)) -> Path {
    let mut path = Path::new();
    f(&mut path);
    path
}

fn line(length: f32) -> Path {
    build(|q| q.line_to(length, 0.0))
}

/// The x range of each subpath.
fn spans(path: &Path) -> Vec<(f32, f32)> {
    let mut out: Vec<(f32, f32)> = Vec::new();
    for s in path.flatten(&ID, 0.1) {
        if s.index_in_sub_path() == 0 {
            out.push((s.start().x, s.end().x));
        }
        out.last_mut().unwrap().1 = s.end().x;
    }
    out
}

fn cut(length: f32, lengths: &[f32], offset: f32) -> Vec<(f32, f32)> {
    spans(&dashed(&line(length), lengths, offset, &ID, 0.1))
}

#[test]
fn b3_dashes_alternate_on_and_off() {
    // The documented example: a line of 2, a gap of 3, a line of 4, a gap of 5.
    let got = cut(20.0, &[2.0, 3.0, 4.0, 5.0], 0.0);
    assert_eq!(got, [(0.0, 2.0), (5.0, 9.0), (14.0, 16.0), (19.0, 20.0)]);
}

#[test]
fn b3_dash_offset_starts_inside_the_pattern() {
    // The documented example: offset 20 into "20 10" skips the first dash.
    assert_eq!(cut(50.0, &[20.0, 10.0], 20.0), [(10.0, 30.0), (40.0, 50.0)]);
    assert_eq!(cut(30.0, &[20.0, 10.0], 5.0), [(0.0, 15.0), (25.0, 30.0)]);
    let base = cut(30.0, &[20.0, 10.0], 5.0);
    assert_eq!(cut(30.0, &[20.0, 10.0], 35.0), base);
    assert_eq!(cut(30.0, &[20.0, 10.0], -25.0), base);
}

#[test]
fn b3_dash_pattern_carries_across_subpaths() {
    let path = build(|q| {
        q.line_to(5.0, 0.0);
        q.move_to(100.0, 0.0);
        q.line_to(110.0, 0.0);
    });
    // 5 of the 8 are used up by the first subpath, 3 are left for the second.
    let got = spans(&dashed(&path, &[8.0, 2.0], 0.0, &ID, 0.1));
    assert_eq!(got, [(0.0, 5.0), (100.0, 103.0), (105.0, 110.0)]);
}

#[test]
fn b3_unusable_dashes_leave_the_path_solid() {
    for lengths in [&[][..], &[0.0, 0.0], &[-1.0, f32::NAN], &[1e-6, 1e-6]] {
        assert_eq!(
            dashed(&line(100.0), lengths, 0.0, &ID, 0.1),
            line(100.0),
            "{lengths:?}"
        );
    }
    let whole = Stroke::new(2.0).with_dashes([0.0, 0.0], 0.0);
    let plain = Stroke::new(2.0);
    let outline = |s: &Stroke| stroke_to_path(&line(9.0), s, &ID, 0.1);
    assert_eq!(outline(&whole), outline(&plain));
    assert_eq!(cut(9.0, &[f32::INFINITY, 1.0], 0.0), [(0.0, 9.0)]);
}

#[test]
fn b3_odd_dash_lists_swap_on_and_off_each_repeat() {
    assert_eq!(cut(12.0, &[3.0], 0.0), [(0.0, 3.0), (6.0, 9.0)]);
    assert_eq!(cut(12.0, &[3.0], 3.0), [(3.0, 6.0), (9.0, 12.0)]);
}

#[test]
fn b3_dashes_are_measured_after_the_transform_and_go_round_corners() {
    let double = AffineTransform::scale(2.0, 2.0);
    let got = spans(&dashed(&line(10.0), &[8.0, 4.0], 0.0, &double, 0.1));
    assert_eq!(got, [(0.0, 8.0), (12.0, 20.0)]);
    let square = build(|q| q.add_rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)));
    let dashes = dashed(&square, &[15.0, 10.0], 0.0, &ID, 0.1);
    let want = [
        p(0.0, 0.0),
        p(10.0, 0.0),
        p(10.0, 5.0),
        p(5.0, 10.0),
        p(0.0, 10.0),
        p(0.0, 0.0),
    ];
    assert_eq!(dashes.as_view().points(), want);
    assert!(!dashes.as_view().verbs().contains(&PathVerb::Close));
}

#[test]
fn b3_dashes_on_a_curve_stay_curves_of_the_right_length() {
    let circle = build(|q| q.add_ellipse(Rect::new(0.0, 0.0, 100.0, 100.0)));
    let dashes = dashed(&circle, &[17.0, 13.0], 0.0, &ID, 0.01);
    assert!(dashes.as_view().verbs().contains(&PathVerb::CubicTo));
    let mut lengths = Vec::new();
    for s in dashes.flatten(&ID, 0.002) {
        if s.index_in_sub_path() == 0 {
            lengths.push(0.0);
        }
        *lengths.last_mut().unwrap() += s.line().length();
        let r = s.start().distance_from(p(50.0, 50.0));
        assert!((r - 50.0).abs() < 1e-3, "{r}");
    }
    lengths.pop(); // cut short by the end
    assert_eq!(lengths.len(), 10);
    assert!(
        lengths.iter().all(|l| (l - 17.0).abs() < 0.02),
        "{lengths:?}"
    );
}

#[test]
fn b3_a_strokes_own_dashes_are_applied_before_outlining() {
    let stroke = Stroke::new(2.0)
        .with_dashes([4.0, 6.0], 0.0)
        .with_cap(Cap::Square);
    let got = stroke_to_path(&line(20.0), &stroke, &ID, 0.1);
    let want = build(|q| {
        q.add_rectangle(Rect::new(-1.0, -1.0, 6.0, 2.0));
        q.add_rectangle(Rect::new(9.0, -1.0, 6.0, 2.0));
    });
    assert_eq!(got.bounds(), want.bounds());
    for x in 0..80 {
        let q = p(x as f32 * 0.25 - 2.1, 0.3);
        assert_eq!(got.contains(q, 0.1), want.contains(q, 0.1), "{q:?}");
    }
    let dots = Stroke::new(2.0)
        .with_dashes([0.0, 5.0], 0.0)
        .with_cap(Cap::Round);
    let dots = stroke_to_path(&line(9.0), &dots, &ID, 0.1);
    assert!(dots.contains(p(5.9, 0.0), 0.01) && !dots.contains(p(2.5, 0.0), 0.01));
}

#[test]
fn b3_arrowheads_have_the_given_size_and_stop_the_stroke_at_their_base() {
    let stroke = Stroke::new(2.0).with_cap(Cap::Round);
    let (start, end) = (Arrowhead::new(6.0, 5.0), Arrowhead::new(10.0, 12.0));
    let got = stroke_with_arrowheads(&line(40.0), &stroke, start, end, &ID, 0.1);
    let want = build(|q| {
        q.add_rectangle(Rect::new(5.0, -1.0, 23.0, 2.0));
        q.add_triangle(p(5.0, 3.0), p(0.0, 0.0), p(5.0, -3.0));
        q.add_triangle(p(28.0, -5.0), p(40.0, 0.0), p(28.0, 5.0));
    });
    assert_eq!(got, want);
    // An end without a head keeps the stroke's cap.
    let one = stroke_with_arrowheads(&line(40.0), &stroke, Arrowhead::NONE, end, &ID, 0.1);
    assert!((one.tight_bounds().unwrap().x() + 1.0).abs() < 1e-5);
    let none = stroke_with_arrowheads(
        &line(40.0),
        &stroke,
        Arrowhead::NONE,
        Arrowhead::new(5.0, 0.0),
        &ID,
        0.1,
    );
    assert_eq!(none, stroke_to_path(&line(40.0), &stroke, &ID, 0.1));
}

#[test]
fn b3_arrowheads_share_a_short_path_and_skip_closed_ones_syrp_choice() {
    let head = Arrowhead::new(4.0, 30.0);
    let got = stroke_with_arrowheads(&line(20.0), &Stroke::new(2.0), head, head, &ID, 0.1);
    let want = build(|q| {
        q.add_triangle(p(10.0, 2.0), p(0.0, 0.0), p(10.0, -2.0));
        q.add_triangle(p(10.0, -2.0), p(20.0, 0.0), p(10.0, 2.0));
    });
    assert_eq!(got, want);
    let ring = build(|q| q.add_ellipse(Rect::new(0.0, 0.0, 9.0, 9.0)));
    let stroke = Stroke::new(1.0);
    let with = stroke_with_arrowheads(&ring, &stroke, head, head, &ID, 0.1);
    assert_eq!(with, stroke_to_path(&ring, &stroke, &ID, 0.1));
}

#[test]
fn b3_infinite_arrowheads_are_not_drawn_syrp_choice() {
    let stroke = Stroke::new(2.0);
    let draw = |head| stroke_with_arrowheads(&line(40.0), &stroke, head, head, &ID, 0.1);
    let plain = draw(Arrowhead::NONE);
    assert_eq!(draw(Arrowhead::new(5.0, f32::INFINITY)), plain);
    assert_eq!(draw(Arrowhead::new(f32::INFINITY, 5.0)), plain);
}

#[test]
fn b3_arrowhead_on_a_curve_points_from_its_base_to_the_end() {
    use std::f32::consts::FRAC_PI_2;
    let quarter = build(|q| q.add_centred_arc(p(0.0, 0.0), 50.0, 50.0, 0.0, 0.0, FRAC_PI_2, true));
    let head = Arrowhead::new(20.0, 15.0);
    let got = stroke_with_arrowheads(
        &quarter,
        &Stroke::new(8.0),
        Arrowhead::NONE,
        head,
        &ID,
        0.05,
    );
    // The base is 15 back along the arc, at 90 degrees minus 15 / 50 of a radian.
    let base = p(50.0 * 0.3_f32.cos(), -50.0 * 0.3_f32.sin());
    let tip = p(50.0, 0.0);
    let axis = (tip - base) * (1.0 / tip.distance_from(base) as f32);
    for side in [-1.0, 1.0] {
        let corner = base + p(-axis.y, axis.x) * (10.0 * side);
        let pts = got.as_view().points();
        assert!(
            pts.iter().any(|q| q.distance_from(corner) < 0.05),
            "{corner:?}"
        );
    }
    // No gap where the curved shaft meets the straight base.
    for i in -39..=39 {
        let q = base + p(-axis.y, axis.x) * (i as f32 * 0.1) - axis * 0.02;
        assert!(got.contains(q, 0.01), "{q:?}");
    }
}

proptest! {
    /// Dashes and gaps together are the whole path: swapping them gives the complement.
    #[test]
    fn b3_dashes_and_their_gaps_add_up_to_the_path(
        c in prop::collection::vec(-50.0_f32..50.0, 12),
        on in 0.5_f32..20.0, off in 0.5_f32..20.0, offset in -100.0_f32..100.0,
        closed in any::<bool>(),
    ) {
        let path = build(|q| {
            q.move_to(c[0], c[1]);
            q.cubic_to(c[2], c[3], c[4], c[5], c[6], c[7]);
            q.quad_to(c[8], c[9], c[10], c[11]);
            if closed {
                q.close();
            }
        });
        let part = |offset: f32| dashed(&path, &[on, off], offset, &ID, 0.05).length_with(&ID, 0.05);
        let (dashes, gaps) = (part(offset), dashed(&path, &[off, on], offset - on, &ID, 0.05));
        let total = path.length_with(&ID, 0.05);
        let sum = dashes + gaps.length_with(&ID, 0.05);
        prop_assert!((sum - total).abs() < 0.5, "{} of {}", sum, total);
        for s in gaps.flatten(&ID, 0.05) {
            let near = path.nearest_point_with(s.start(), &ID, 0.01).unwrap().point();
            prop_assert!(near.distance_from(s.start()) < 0.1);
        }
    }
}
