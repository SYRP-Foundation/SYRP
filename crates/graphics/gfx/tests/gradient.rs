//! B4-B6: gradients, fill types and their properties.

use proptest::prelude::*;
use syrp_geom::{AffineTransform, Point};
use syrp_gfx::{ColourExt, ColourGradient, FillType, colours};
use syrp_gfx_api::{BrushKind, Colour, ImageHandle};

fn horiz() -> ColourGradient {
    ColourGradient::horizontal(colours::BLACK, 0.0, colours::WHITE, 10.0)
}

#[test]
fn b4_constructors_and_kind() {
    let g = ColourGradient::linear(
        colours::RED,
        Point::new(1.0, 2.0),
        colours::BLUE,
        Point::new(3.0, 4.0),
    );
    assert!(!g.is_radial());
    assert_eq!(
        (g.colour_at(0), g.colour_at(1), g.colour_at(2)),
        (Some(colours::RED), Some(colours::BLUE), None)
    );
    let r = ColourGradient::radial(
        colours::RED,
        Point::new(0.0, 0.0),
        colours::BLUE,
        Point::new(3.0, 4.0),
    );
    assert!(r.is_radial());
    let v = ColourGradient::vertical(colours::RED, 1.0, colours::BLUE, 5.0);
    assert!(
        matches!(v.to_brush().as_view().kind(), BrushKind::Linear { start, end, .. }
        if start == Point::new(0.0, 1.0) && end == Point::new(0.0, 5.0))
    );
}

#[test]
fn b4_add_remove_set_colour() {
    let mut g = horiz();
    assert_eq!(g.add_colour(0.5, colours::RED), 1);
    assert_eq!(g.add_colour(0.25, colours::LIME), 1);
    assert_eq!(g.num_colours(), 4);
    assert_eq!(g.proportion_at(1), Some(0.25));
    assert!(g.set_colour(1, colours::BLUE));
    assert_eq!(g.colour_at(1), Some(colours::BLUE));
    assert!(!g.set_colour(9, colours::BLUE));
    assert!(g.remove_colour(1));
    assert!(!g.remove_colour(9));
    assert_eq!(g.num_colours(), 3);
    assert_eq!(g.add_colour(f32::NAN, colours::RED), 1);
    assert_eq!(g.add_colour(7.0, colours::RED), g.num_colours() - 1);
}

#[test]
fn b4_colour_at_position_interpolates_and_clamps() {
    let g = horiz();
    assert_eq!(g.colour_at_position(0.0), colours::BLACK);
    assert_eq!(g.colour_at_position(1.0), colours::WHITE);
    assert_eq!(g.colour_at_position(0.5).argb(), 0xff80_8080);
    assert_eq!(g.colour_at_position(-5.0), colours::BLACK);
    assert_eq!(g.colour_at_position(5.0), colours::WHITE);
    let mut m = horiz();
    m.add_colour(0.5, colours::RED);
    assert_eq!(m.colour_at_position(0.5), colours::RED);
    assert_eq!(m.colour_at_position(0.25).argb(), 0xff80_0000);
}

#[test]
fn b4_equal_stops_make_a_hard_edge() {
    let mut g = ColourGradient::horizontal(colours::BLACK, 0.0, colours::WHITE, 1.0);
    g.add_colour(0.5, colours::RED);
    g.add_colour(0.5, colours::BLUE);
    assert_eq!(g.colour_at(1), Some(colours::RED));
    assert_eq!(g.colour_at(2), Some(colours::BLUE));
    assert_eq!(g.colour_at_position(0.5), colours::BLUE);
    assert!(g.colour_at_position(0.4999).red() > 200);
    assert!(g.colour_at_position(0.5001).blue() > 200);
    // The contract's stable sort keeps the order, so the brush keeps the edge.
    let brush = g.to_brush();
    let stops = brush.as_view().stops();
    assert_eq!(
        (stops[1].colour(), stops[2].colour()),
        (colours::RED, colours::BLUE)
    );
}

#[test]
fn b4_empty_gradient_syrp_choice() {
    let mut g = horiz();
    g.remove_colour(0);
    g.remove_colour(0);
    assert_eq!(g.colour_at_position(0.5), Colour::TRANSPARENT);
    assert!(g.is_invisible() && !g.is_opaque());
}

#[test]
fn b4_opacity_flags_and_multiply() {
    let mut g = horiz();
    assert!(g.is_opaque() && !g.is_invisible());
    g.multiply_opacity(0.5);
    assert!(!g.is_opaque());
    assert_eq!(g.colour_at(0).unwrap().alpha(), 128);
    g.multiply_opacity(0.0);
    assert!(g.is_invisible());
}

#[test]
fn b4_with_transform_moves_points() {
    let g = ColourGradient::linear(
        colours::RED,
        Point::new(0.0, 0.0),
        colours::BLUE,
        Point::new(2.0, 0.0),
    );
    let moved = g.with_transform(&AffineTransform::translation(1.0, 3.0));
    assert!(
        matches!(moved.to_brush().as_view().kind(), BrushKind::Linear { start, end, .. }
        if start == Point::new(1.0, 3.0) && end == Point::new(3.0, 3.0))
    );
    assert_eq!(moved.num_colours(), 2);
    let r = ColourGradient::radial(
        colours::RED,
        Point::new(0.0, 0.0),
        colours::BLUE,
        Point::new(3.0, 4.0),
    );
    let scaled = r.with_transform(&AffineTransform::scale(2.0, 2.0));
    assert!(
        matches!(scaled.to_brush().as_view().kind(), BrushKind::Radial { radius, .. } if radius == 10.0)
    );
}

#[test]
fn b4_to_brush_radial_radius_is_edge_distance() {
    let r = ColourGradient::radial(
        colours::RED,
        Point::new(1.0, 1.0),
        colours::BLUE,
        Point::new(4.0, 5.0),
    );
    assert!(
        matches!(r.to_brush().as_view().kind(), BrushKind::Radial { centre, radius, .. }
        if centre == Point::new(1.0, 1.0) && radius == 5.0)
    );
}

#[test]
fn b5_kinds_and_opacity() {
    let c = FillType::from_colour(colours::RED);
    let g = FillType::from_gradient(horiz());
    let t = FillType::from_tiled_image(ImageHandle::from_raw(7), AffineTransform::IDENTITY);
    assert!(c.is_colour() && !c.is_gradient() && !c.is_tiled_image());
    assert!(g.is_gradient() && g.gradient().is_some() && t.is_tiled_image());
    assert_eq!(t.tiled_image().unwrap().0, ImageHandle::from_raw(7));
    assert_eq!(c.colour(), Some(colours::RED));
    assert_eq!(c.opacity(), 1.0);
    assert_eq!(c.clone().with_opacity(0.25).opacity(), 0.25);
    assert_eq!(c.clone().with_opacity(f32::NAN).opacity(), 0.0);
    assert_eq!(c.clone().with_opacity(0.5).with_opacity(0.8).opacity(), 0.8);
    assert_ne!(c, c.clone().with_opacity(0.5));
    assert_eq!(c, FillType::from_colour(colours::RED));
}

#[test]
fn b5_is_invisible() {
    assert!(FillType::from_colour(Colour::TRANSPARENT).is_invisible());
    assert!(
        FillType::from_colour(colours::RED)
            .with_opacity(0.0)
            .is_invisible()
    );
    assert!(!FillType::from_colour(colours::RED).is_invisible());
    let mut g = horiz();
    g.multiply_opacity(0.0);
    assert!(FillType::from_gradient(g).is_invisible());
    let t = FillType::from_tiled_image(ImageHandle::from_raw(1), AffineTransform::IDENTITY);
    assert!(!t.is_invisible() && t.with_opacity(0.0).is_invisible());
}

#[test]
fn b5_transformed() {
    let by = AffineTransform::translation(2.0, 0.0);
    let c = FillType::from_colour(colours::RED);
    assert_eq!(c.clone().transformed(&by), c);
    let t = FillType::from_tiled_image(ImageHandle::from_raw(1), AffineTransform::scale(2.0, 2.0))
        .with_opacity(0.5);
    let moved = t.transformed(&by);
    assert_eq!(moved.opacity(), 0.5);
    assert_eq!(
        moved.tiled_image().unwrap().1,
        AffineTransform::scale(2.0, 2.0).followed_by(&by)
    );
    let g = FillType::from_gradient(horiz()).transformed(&by);
    assert!(
        matches!(g.as_brush().unwrap().as_view().kind(), BrushKind::Linear { start, .. } if start == Point::new(2.0, 0.0))
    );
}

#[test]
fn b5_as_brush_applies_opacity_and_tiled_has_none() {
    let b = FillType::from_colour(colours::RED)
        .with_opacity(0.5)
        .as_brush()
        .unwrap();
    assert_eq!(
        b.as_view().kind(),
        BrushKind::Solid(colours::RED.with_alpha_u8(128))
    );
    let g = FillType::from_gradient(horiz())
        .with_opacity(0.5)
        .as_brush()
        .unwrap();
    assert!(
        g.as_view()
            .stops()
            .iter()
            .all(|s| s.colour().alpha() == 128)
    );
    let t = FillType::from_tiled_image(ImageHandle::from_raw(1), AffineTransform::IDENTITY);
    assert!(t.as_brush().is_none());
}

fn stops_strategy() -> impl Strategy<Value = Vec<(f32, u32)>> {
    prop::collection::vec((0.0f32..=1.0, any::<u32>()), 0..8)
}

proptest! {
    #[test]
    fn b6_colour_at_position_is_continuous_between_stops(
        gaps in prop::collection::vec(0.1f32..0.4, 1..3),
        colours_ in prop::collection::vec(any::<u32>(), 5),
        probe in 0.0f32..1.0,
    ) {
        let mut g = ColourGradient::horizontal(Colour::from_argb(colours_[0]), 0.0, Colour::from_argb(colours_[1]), 1.0);
        let mut at = 0.0;
        for (i, gap) in gaps.iter().enumerate() {
            at += gap;
            if at < 0.99 { g.add_colour(at, Colour::from_argb(colours_[2 + i])); }
        }
        let delta = 0.0005;
        // Stops are at least 0.1 apart, so a step of delta moves a channel by at most
        // 255 * delta / 0.1 plus rounding, unless the step crosses a stop (checked separately).
        let (a, b) = (g.colour_at_position(probe), g.colour_at_position(probe + delta));
        let near_stop = (0..g.num_colours()).any(|i| {
            let p = g.proportion_at(i).unwrap();
            probe <= p && p <= probe + delta
        });
        if !near_stop {
            for (x, y) in a.to_rgba().into_iter().zip(b.to_rgba()) {
                prop_assert!(x.abs_diff(y) <= 3, "{a:?} {b:?} at {probe}");
            }
        }
    }

    #[test]
    fn b6_stops_stay_sorted_and_in_range(stops in stops_strategy(), probe in -2.0f32..3.0) {
        let mut g = ColourGradient::horizontal(colours::BLACK, 0.0, colours::WHITE, 1.0);
        for (p, c) in stops { g.add_colour(p, Colour::from_argb(c)); }
        let ps: Vec<f32> = (0..g.num_colours()).map(|i| g.proportion_at(i).unwrap()).collect();
        prop_assert!(ps.windows(2).all(|w| w[0] <= w[1]));
        prop_assert!(ps.iter().all(|p| (0.0..=1.0).contains(p)));
        let c = g.colour_at_position(probe);
        // Channel values lie between the extremes of the stops.
        for i in 0..4 {
            let vals: Vec<u8> = (0..g.num_colours()).map(|k| g.colour_at(k).unwrap().to_rgba()[i]).collect();
            prop_assert!(c.to_rgba()[i] >= *vals.iter().min().unwrap());
            prop_assert!(c.to_rgba()[i] <= *vals.iter().max().unwrap());
        }
        prop_assert_eq!(g.to_brush().as_view().stops().len(), g.num_colours());
    }
}
