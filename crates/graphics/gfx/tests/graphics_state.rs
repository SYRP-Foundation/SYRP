// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-3.1-01 B4: the state stack, transforms, clipping and layers of `Graphics`.

use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};

use proptest::prelude::*;
use syrp_error::Diagnostic;
use syrp_geom::{AffineTransform, Point, Rect, RectList};
use syrp_gfx::{
    ColourExt, ColourGradient, FillType, Graphics, GraphicsError, PathExt, PathQuery, colours,
};
use syrp_gfx_api::{BrushKind, DisplayList, FillRule, ImageHandle, Op, Path};

const ID: AffineTransform = AffineTransform::IDENTITY;

fn r(x: f32, y: f32, w: f32, h: f32) -> Rect<f32> {
    Rect::new(x, y, w, h)
}

/// Records into a new list with a 100 by 100 clip.
fn record(f: impl FnOnce(&mut Graphics<'_>)) -> DisplayList {
    let mut list = DisplayList::new();
    f(&mut Graphics::new(&mut list, Rect::new(0, 0, 100, 100)));
    list
}

fn names(list: &DisplayList) -> Vec<&'static str> {
    let name = |op| match op {
        Op::FillRect { .. } => "fill_rect",
        Op::PushClipRect { .. } => "clip_rect",
        Op::PushClipPath { .. } => "clip_path",
        Op::PushClipMask { .. } => "clip_mask",
        Op::PushTransform { .. } => "transform",
        Op::PushLayer { .. } => "layer",
        Op::Pop => "pop",
        _ => "other",
    };
    list.ops().map(name).collect()
}

fn bounds_after(f: impl FnOnce(&mut Graphics<'_>)) -> Rect<f32> {
    let mut out = Rect::default();
    record(|g| {
        f(g);
        out = g.clip_bounds();
    });
    out
}

#[test]
fn b4_restore_pops_exactly_what_its_scope_pushed() {
    let list = record(|g| {
        g.add_transform(&AffineTransform::scale(2.0, 2.0));
        g.save_state();
        g.set_origin(Point::new(1, 1));
        g.reduce_clip_region(r(0.0, 0.0, 9.0, 9.0));
        g.save_state();
        g.restore_state().unwrap();
        g.fill_all();
        g.restore_state().unwrap();
        g.fill_all();
    });
    let want = [
        "transform",
        "transform",
        "clip_rect",
        "fill_rect",
        "pop",
        "pop",
        "fill_rect",
        "pop",
    ];
    assert_eq!(names(&list), want);
    assert_eq!(list.open_scopes(), 0);
}

#[test]
fn b4_restore_brings_back_fill_transform_and_clip() {
    let list = record(|g| {
        g.set_colour(colours::RED);
        g.save_state();
        g.set_gradient_fill(&ColourGradient::vertical(
            colours::RED,
            0.0,
            colours::BLUE,
            9.0,
        ));
        g.set_origin(Point::new(5, 5));
        g.restore_state().unwrap();
        g.fill_all();
    });
    let Some(Op::FillRect { rect, brush, .. }) = list.ops().last() else {
        panic!("{list:?}");
    };
    assert_eq!(rect, r(0.0, 0.0, 100.0, 100.0));
    assert_eq!(brush.kind(), BrushKind::Solid(colours::RED));
}

#[test]
fn b4_dropping_closes_every_scope_it_opened_and_no_other() {
    let mut list = DisplayList::new();
    list.push_clip_rect(r(0.0, 0.0, 50.0, 50.0));
    {
        let mut g = Graphics::new(&mut list, r(0.0, 0.0, 50.0, 50.0));
        g.set_origin(Point::new(1, 1));
        g.save_state();
        g.reduce_clip_region(r(0.0, 0.0, 9.0, 9.0));
        g.begin_transparency_layer(0.5);
        g.add_transform(&AffineTransform::scale(2.0, 2.0));
    }
    assert_eq!(list.open_scopes(), 1);
    assert_eq!(names(&list)[5..], ["pop"; 4]);
}

#[test]
fn b4_scoped_save_state_restores_everything_saved_inside_it() {
    let list = record(|g| {
        {
            let mut inner = g.scoped_save_state();
            inner.save_state();
            inner.begin_transparency_layer(1.0);
            inner.reduce_clip_region(r(0.0, 0.0, 1.0, 1.0));
            let mut nested = inner.scoped_save_state();
            nested.set_origin(Point::new(3, 3));
        }
        assert_eq!(g.clip_bounds(), r(0.0, 0.0, 100.0, 100.0));
        assert_eq!(g.restore_state(), Err(GraphicsError::NothingToRestore));
    });
    assert_eq!(
        names(&list),
        ["layer", "clip_rect", "transform", "pop", "pop", "pop"]
    );
}

#[test]
fn b4_opacity_and_fill_types_set_the_brush() {
    fn gradient() -> ColourGradient {
        ColourGradient::horizontal(colours::RED, 0.0, colours::BLUE, 9.0)
    }
    let brush = |f: fn(&mut Graphics<'_>)| {
        let list = record(|g| {
            f(g);
            g.fill_all();
        });
        let Some(Op::FillRect { brush, .. }) = list.get(0) else {
            panic!()
        };
        (brush.kind(), brush.stops().to_vec())
    };
    let solid = |c| (BrushKind::Solid(c), Vec::new());
    assert_eq!(brush(|_| ()), solid(colours::BLACK));
    let half_red = colours::RED.with_alpha(0.5);
    let got = brush(|g| {
        let fill = FillType::from_colour(colours::RED).with_opacity(0.5);
        g.set_fill_type(&fill).unwrap();
    });
    assert_eq!(got, solid(half_red));
    let plain = brush(|g| g.set_gradient_fill(&gradient()));
    assert!(matches!(plain.0, BrushKind::Linear { .. }) && plain.1.len() == 2);
    // The opacity of the context does not apply to a gradient.
    let faded = brush(|g| {
        g.set_gradient_fill(&gradient());
        g.set_opacity(0.1);
    });
    assert_eq!(faded, plain);
}

#[test]
fn b4_unmatched_calls_are_coded_errors_and_change_nothing() {
    let list = record(|g| {
        g.reduce_clip_region(r(0.0, 0.0, 9.0, 9.0));
        assert_eq!(g.restore_state(), Err(GraphicsError::NothingToRestore));
        assert_eq!(g.end_transparency_layer(), Err(GraphicsError::NoLayerToEnd));
        g.save_state();
        assert_eq!(g.end_transparency_layer(), Err(GraphicsError::NoLayerToEnd));
        g.begin_transparency_layer(0.5);
        assert_eq!(g.restore_state(), Err(GraphicsError::NothingToRestore));
        assert_eq!(g.clip_bounds().width(), 9.0);
    });
    assert_eq!(names(&list), ["clip_rect", "layer", "pop", "pop"]);
    let toml = include_str!("../../../../errors/gfx.toml");
    for error in [GraphicsError::NothingToRestore, GraphicsError::NoLayerToEnd] {
        let line = format!("code = \"{}\"", error.code().as_str());
        assert!(toml.lines().any(|l| l.trim() == line), "{line}");
    }
}

#[test]
fn b4_layers_save_the_state_and_record_their_opacity() {
    let list = record(|g| {
        g.begin_transparency_layer(0.25);
        g.set_colour(colours::RED);
        g.reduce_clip_region(r(0.0, 0.0, 9.0, 9.0));
        g.end_transparency_layer().unwrap();
        g.fill_all();
    });
    assert_eq!(
        names(&list),
        ["layer", "clip_rect", "pop", "pop", "fill_rect"]
    );
    assert!(matches!(
        list.get(0),
        Some(Op::PushLayer { opacity: 0.25, .. })
    ));
    let Some(Op::FillRect { brush, .. }) = list.get(4) else {
        panic!()
    };
    assert_eq!(brush.kind(), BrushKind::Solid(colours::BLACK));
}

#[test]
fn b4_transforms_apply_newest_first_and_the_identity_is_not_recorded() {
    let bounds = bounds_after(|g| {
        g.add_transform(&AffineTransform::translation(10.0, 0.0));
        g.add_transform(&AffineTransform::scale(2.0, 2.0));
    });
    // User x maps to 2 x + 10.
    assert_eq!(bounds, r(-5.0, 0.0, 50.0, 50.0));
    let list = record(|g| {
        g.add_transform(&ID);
        g.set_origin(Point::new(0, 0));
    });
    assert!(list.is_empty());
}

#[test]
fn b4_clip_bounds_are_exact_for_upright_rectangles() {
    let area = r(10.5, 20.0, 30.0, 40.0);
    let clip = |t: AffineTransform| {
        bounds_after(|g| {
            g.add_transform(&t);
            g.reduce_clip_region(area);
        })
    };
    assert_eq!(clip(ID), area);
    assert_eq!(clip(AffineTransform::translation(0.25, -7.0)), area);
    assert_eq!(clip(AffineTransform::scale(1.5, 0.75)), area);
    let quarter = clip(AffineTransform::rotation(FRAC_PI_2).translated(90.0, 0.0));
    for (got, want) in [
        (quarter.x(), area.x()),
        (quarter.y(), area.y()),
        (quarter.right(), area.right()),
        (quarter.bottom(), area.bottom()),
    ] {
        assert!((got - want).abs() < 1e-4, "{quarter:?}");
    }
}

#[test]
fn b4_clip_bounds_are_conservative_under_rotation() {
    let bounds = bounds_after(|g| {
        g.add_transform(&AffineTransform::rotation(FRAC_PI_4).translated(50.0, 50.0));
        g.reduce_clip_region(r(-10.0, -10.0, 20.0, 20.0));
    });
    assert!(
        bounds
            .expanded(1e-3, 1e-3)
            .contains(&r(-10.0, -10.0, 20.0, 20.0))
    );
    assert!(bounds.width() < 41.0, "{bounds:?}");
}

#[test]
fn b4_reduce_clip_region_reports_whether_anything_is_left() {
    record(|g| {
        assert!(g.reduce_clip_region(Rect::new(0, 0, 50, 50)));
        assert!(g.clip_region_intersects(Rect::new(49, 49, 5, 5)));
        assert!(!g.clip_region_intersects(Rect::new(50, 0, 5, 5)));
        assert!(!g.reduce_clip_region(Rect::new(60, 0, 5, 5)));
        assert!(g.is_clip_empty() && g.clip_bounds().is_empty());
        assert!(!g.clip_region_intersects(Rect::new(0, 0, 100, 100)));
    });
}

#[test]
fn b4_rect_list_clip_is_one_path_with_tight_bounds() {
    let mut region = RectList::from_rect(Rect::new(10, 10, 10, 10));
    region.add(Rect::new(50, 40, 10, 10));
    region.add(Rect::new(200, 0, 10, 10));
    let list = record(|g| {
        assert!(g.reduce_clip_region_to_list(&region));
        // The rectangle outside the clip does not widen the bounds.
        assert_eq!(g.clip_bounds(), r(10.0, 10.0, 50.0, 40.0));
    });
    let Some(Op::PushClipPath { path, .. }) = list.get(0) else {
        panic!()
    };
    assert_eq!(path.points().len(), 12);
    assert!(path.contains(Point::new(55.0, 45.0), 0.1));
    let list = record(|g| {
        assert!(g.reduce_clip_region_to_list(&RectList::from_rect(Rect::new(1, 1, 2, 2))));
        assert!(!g.reduce_clip_region_to_list(&RectList::<i32>::new()));
    });
    assert_eq!(names(&list), ["clip_rect", "clip_rect", "pop", "pop"]);
}

#[test]
fn b4_path_and_image_clips_record_their_transform() {
    let mut path = Path::new();
    path.add_rectangle(r(0.0, 0.0, 10.0, 10.0));
    path.set_fill_rule(FillRule::EvenOdd);
    let double = AffineTransform::scale(2.0, 2.0);
    let image = ImageHandle::from_raw(7);
    let list = record(|g| {
        g.set_origin(Point::new(5, 5));
        assert!(g.reduce_clip_region_to_path(&path, &double));
        assert_eq!(g.clip_bounds(), r(0.0, 0.0, 20.0, 20.0));
        assert!(g.reduce_clip_region_to_image(image, &double));
        assert_eq!(g.clip_bounds(), r(0.0, 0.0, 20.0, 20.0));
        assert!(!g.reduce_clip_region_to_path(&Path::new(), &ID));
    });
    let Some(Op::PushClipPath { path: got, .. }) = list.get(1) else {
        panic!()
    };
    assert_eq!(got, path.transformed(&double).as_view());
    assert!(matches!(
        list.get(2),
        Some(Op::PushClipMask { image: i, transform, .. }) if i == image && transform == double
    ));
}

#[test]
fn b4_exclude_records_an_even_odd_hole_syrp_choice() {
    let list = record(|g| {
        g.exclude_clip_region(Rect::new(40, 40, 10, 10));
        assert_eq!(g.clip_bounds(), r(0.0, 0.0, 100.0, 100.0));
        g.exclude_clip_region(Rect::new(500, 0, 10, 10)); // outside: not recorded
    });
    assert_eq!(names(&list), ["clip_path", "pop"]);
    let Some(Op::PushClipPath { path, .. }) = list.get(0) else {
        panic!()
    };
    assert_eq!(path.fill_rule(), FillRule::EvenOdd);
    let mut want = Path::new();
    want.add_rectangle(r(-1.0, -1.0, 102.0, 102.0));
    want.add_rectangle(r(40.0, 40.0, 10.0, 10.0));
    assert_eq!(path.points(), want.as_view().points());
}

#[test]
fn b4_exclude_shrinks_the_bounds_only_when_it_covers_a_side() {
    let after = |x, y, w, h| bounds_after(|g| g.exclude_clip_region(Rect::new(x, y, w, h)));
    assert_eq!(after(-5, 0, 35, 100), r(30.0, 0.0, 70.0, 100.0));
    assert_eq!(after(0, 90, 100, 50), r(0.0, 0.0, 100.0, 90.0));
    assert_eq!(after(0, 0, 50, 50), r(0.0, 0.0, 100.0, 100.0));
    record(|g| {
        g.exclude_clip_region(Rect::new(0, 0, 100, 100));
        assert!(g.is_clip_empty());
    });
}

#[test]
fn b4_nothing_is_drawn_while_the_clip_is_empty() {
    let list = record(|g| {
        g.reduce_clip_region(Rect::new(0, 0, 0, 0));
        g.fill_all();
        g.fill_all_with(colours::RED);
        g.fill_rect(Rect::new(0, 0, 50, 50));
    });
    assert_eq!(names(&list), ["clip_rect", "pop"]);
    // A transform that flattens the plane leaves nothing either.
    let list = record(|g| {
        g.add_transform(&AffineTransform::scale(0.0, 1.0));
        assert!(g.is_clip_empty());
        g.fill_all();
    });
    assert_eq!(names(&list), ["transform", "pop"]);
}

/// Whether the clips recorded in `list` leave `q` (in starting space) drawable.
fn is_drawable(list: &DisplayList, q: Point<f64>) -> bool {
    let mut to_base = ID;
    let mut inside = Rect::new(0.0, 0.0, 100.0, 100.0).contains_point(q);
    for op in list.ops().take_while(|op| *op != Op::Pop) {
        let local: Point<f32> = to_base.inverted().unwrap().transform_point(q).cast();
        match op {
            Op::PushTransform { transform, .. } => to_base = transform.followed_by(&to_base),
            Op::PushClipRect { rect, .. } => inside &= rect.contains_point(local),
            Op::PushClipPath { path, .. } => inside &= path.contains(local, 0.01),
            _ => {}
        }
    }
    inside
}

proptest! {
    /// Whatever the calls, every point that can still be drawn is inside the clip bounds.
    #[test]
    fn b4_clip_bounds_contain_the_whole_region(
        calls in prop::collection::vec((0..5_u8, [-60.0_f32..100.0, -60.0_f32..100.0, 1.0_f32..120.0, 1.0_f32..120.0]), 1..7),
        probes in prop::collection::vec((0.0_f64..100.0, 0.0_f64..100.0), 60),
    ) {
        let mut to_base = ID;
        let mut bounds = Rect::default();
        let list = record(|g| {
            for (kind, [x, y, w, h]) in calls {
                let mut add = |g: &mut Graphics<'_>, t: AffineTransform| {
                    g.add_transform(&t);
                    to_base = t.followed_by(&to_base);
                };
                match kind {
                    0 => add(g, AffineTransform::rotation(f64::from(x) * 0.05)),
                    1 => add(g, AffineTransform::scale(f64::from(w) / 60.0, f64::from(h) / 60.0)),
                    2 => g.exclude_clip_region(r(x, y, w, h)),
                    3 => {
                        g.reduce_clip_region(r(x, y, w, h));
                    }
                    _ => {
                        let mut e = Path::new();
                        e.add_ellipse(r(x, y, w, h));
                        g.reduce_clip_region_to_path(&e, &ID);
                    }
                }
            }
            bounds = g.clip_bounds();
        });
        for (x, y) in probes {
            let q = Point::new(x, y);
            if is_drawable(&list, q) {
                let local = to_base.inverted().unwrap().transform_point(q).cast();
                prop_assert!(bounds.expanded(0.01, 0.01).contains_point(local), "{:?} {:?}", bounds, local);
            }
        }
    }
}
