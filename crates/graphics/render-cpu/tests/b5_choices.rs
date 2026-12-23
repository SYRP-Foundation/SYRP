// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B5: the two settings, their scenarios, and what JUCE 9.0.4 drew for them on Linux.

mod common;

use common::{RED, area, near, px};
use serde_json::Value;
use syrp_geom::{AffineTransform, Point, Rect};
use syrp_gfx_api::{Brush, Colour, DisplayList, GradientStop, RenderTarget, Renderer};
use syrp_render_cpu::{ClipEdges, CpuRenderer, GradientSpace};

const GRADIENTS: &str = include_str!("../../../../parity/scenarios/gfx/render/gradient_space.json");
const CLIPS: &str = include_str!("../../../../parity/scenarios/gfx/render/clip_edges.json");
const OBSERVED: &str = include_str!("observed/render.json");

fn render(renderer: &mut CpuRenderer, size: (u32, u32), list: &DisplayList) -> RenderTarget {
    let mut target = RenderTarget::with_pixels(size.0, size.1, 1.0).unwrap();
    renderer.render(list, &mut target).unwrap();
    target
}

/// Opaque red to fully transparent blue, across `width` pixels.
fn fading(width: u32) -> DisplayList {
    let stops = [
        GradientStop::new(0.0, RED),
        GradientStop::new(1.0, Colour::from_argb(0x0000_00ff)),
    ];
    let brush = Brush::linear(Point::new(0.0, 0.0), Point::new(width as f32, 0.0), stops);
    let mut list = DisplayList::new();
    list.fill_rect(Rect::new(0, 0, width as i32, 1), &brush);
    list
}

#[test]
fn b5_gradients_mix_straight_colours() {
    let t = render(&mut CpuRenderer::new(), (101, 1), &fading(101));
    near(&t, 50, 0, [64, 0, 64, 128], 1);
}

#[test]
fn b5_gradients_can_mix_premultiplied_colours() {
    let mut renderer = CpuRenderer::new();
    renderer.set_gradient_space(GradientSpace::Premultiplied);
    let t = render(&mut renderer, (101, 1), &fading(101));
    near(&t, 50, 0, [128, 0, 0, 128], 1);
}

#[test]
fn b5_rect_clips_can_have_smooth_edges() {
    let mut renderer = CpuRenderer::new();
    renderer.set_clip_edges(ClipEdges::Smooth);
    let mut list = DisplayList::new();
    list.push_clip_rect(Rect::new(1.5, 1.25, 4.0, 4.0));
    list.fill_rect(Rect::new(0, 0, 8, 8), RED);
    let t = render(&mut renderer, (8, 8), &list);
    near(&t, 1, 3, [128, 0, 0, 128], 1);
    near(&t, 3, 1, [191, 0, 0, 191], 1);
    assert!((area(&t) - 16.0).abs() < 0.1);
}

/// The area that a red fill covers under a clip.
fn clipped_area(transform: AffineTransform, clip: Rect<f32>) -> f64 {
    area(&common::draw(8, 8, |l| {
        l.push_transform(transform);
        l.push_clip_rect(clip);
        l.fill_rect(Rect::new(-50, -50, 100, 100), RED);
    }))
}

#[test]
fn b5_rect_clips_take_every_pixel_they_touch() {
    let t = common::draw(8, 8, |l| {
        l.push_transform(AffineTransform::translation(0.0, 0.25));
        l.push_clip_rect(Rect::new(1.5, 1.0, 4.0, 4.0));
        l.fill_rect(Rect::new(0, 0, 8, 7), RED);
        l.pop();
        l.pop();
        l.fill_rect(Rect::new(7.5, 7.0, 0.5, 0.5), RED);
    });
    // x 1.5..5.5 becomes 1..6 and y 1.25..5.25 becomes 1..6; what is drawn stays smooth.
    let red = [255, 0, 0, 255];
    assert_eq!((px(&t, 1, 1), px(&t, 5, 5)), (red, red));
    assert_eq!((px(&t, 0, 3), px(&t, 6, 3)), ([0; 4], [0; 4]));
    assert_eq!((px(&t, 3, 0), px(&t, 3, 6)), ([0; 4], [0; 4]));
    near(&t, 7, 7, [64, 0, 0, 64], 32);
}

#[test]
fn b5_empty_rect_clips_hide_everything() {
    let still = AffineTransform::IDENTITY;
    for clip in [
        (2.5, 2.5, 0.0, 3.0),
        (2.5, 2.5, 3.0, 0.0),
        (2.5, 2.5, 0.0, 0.0),
    ] {
        let clip = Rect::new(clip.0, clip.1, clip.2, clip.3);
        assert_eq!(clipped_area(still, clip), 0.0, "{clip:?}");
    }
}

#[test]
fn b5_rounding_errors_add_no_pixels_to_a_clip_syrp_choice() {
    let still = AffineTransform::IDENTITY;
    let nearly = Rect::new(1.9995, 2.0, 3.001, 3.0);
    assert_eq!(clipped_area(still, nearly), 9.0);
    let over = Rect::new(1.99, 2.0, 3.0, 3.0);
    assert_eq!(clipped_area(still, over), 12.0);
}

fn colour(v: &Value) -> Colour {
    Colour::from_argb(u32::from_str_radix(v.as_str().unwrap(), 16).unwrap())
}

/// Records the calls of a scenario case.
fn record(case: &Value) -> ((u32, u32), DisplayList) {
    let side = |name| case[name].as_u64().unwrap() as u32;
    let size = (side("width"), side("height"));
    let mut list = DisplayList::new();
    let mut fill = Brush::solid(Colour::BLACK);
    for call in case["calls"].as_array().unwrap() {
        let args = call["args"].as_array().unwrap();
        let n = |i: usize| args[i].as_f64().unwrap();
        let at = |i: usize| Point::new(n(i) as f32, n(i + 1) as f32);
        match call["call"].as_str().unwrap() {
            "addTransform" => {
                list.push_transform(AffineTransform::new(n(0), n(1), n(2), n(3), n(4), n(5)));
            }
            "reduceClipRegion" => {
                list.push_clip_rect(Rect::new(
                    n(0) as f32,
                    n(1) as f32,
                    n(2) as f32,
                    n(3) as f32,
                ));
            }
            "setColour" => fill = Brush::solid(colour(&args[0])),
            "setGradientFill" => {
                let ends = [(0.0, &args[0]), (1.0, &args[3])];
                let stops = ends.map(|(offset, c)| GradientStop::new(offset, colour(c)));
                fill = match args[6].as_bool().unwrap() {
                    false => Brush::linear(at(1), at(4), stops),
                    true => {
                        let (centre, edge) = (at(1), at(4));
                        let radius = (edge.x - centre.x).hypot(edge.y - centre.y);
                        Brush::radial(centre, radius, stops)
                    }
                };
            }
            "fillAll" => list.fill_rect(Rect::new(-500, -500, 1000, 1000), &fill),
            other => panic!("unknown call {other}"),
        }
    }
    (size, list)
}

/// Renders each case both ways: they must agree on the controls and only there.
fn decide(scenario: &str, other: &mut CpuRenderer) {
    let scenario: Value = serde_json::from_str(scenario).unwrap();
    let cases = scenario["cases"].as_array().unwrap();
    assert!(cases.iter().any(|c| c["control"] == true));
    for case in cases {
        let (size, list) = record(case);
        let a = render(&mut CpuRenderer::new(), size, &list);
        let b = render(other, size, &list);
        assert!(area(&a) > 0.0, "{}", case["name"]);
        let furthest = a.pixels().unwrap().iter().zip(b.pixels().unwrap());
        let furthest = furthest.map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        // The harness compares within 2, so a deciding case has to be further apart than twice that.
        let control = case["control"] == true;
        assert!(
            if control { furthest <= 1 } else { furthest > 4 },
            "{}: {furthest}",
            case["name"]
        );
    }
}

#[test]
fn b5_the_gradient_scenario_tells_the_settings_apart() {
    let mut other = CpuRenderer::new();
    other.set_gradient_space(GradientSpace::Premultiplied);
    decide(GRADIENTS, &mut other);
}

#[test]
fn b5_the_clip_scenario_tells_the_settings_apart() {
    let mut other = CpuRenderer::new();
    other.set_clip_edges(ClipEdges::Smooth);
    decide(CLIPS, &mut other);
}

fn hex(text: &str) -> Vec<u32> {
    let words = text.split(' ');
    words.map(|w| u32::from_str_radix(w, 16).unwrap()).collect()
}

/// Calls `f` with the name, the render and the recorded values of every case.
fn observed(scenario: &str, table: &str, mut f: impl FnMut(&str, &RenderTarget, &Value)) {
    let scenario: Value = serde_json::from_str(scenario).unwrap();
    let recorded: Value = serde_json::from_str(OBSERVED).unwrap();
    let cases = scenario["cases"].as_array().unwrap();
    assert_eq!(cases.len(), recorded[table].as_object().unwrap().len());
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let (size, list) = record(case);
        let t = render(&mut CpuRenderer::new(), size, &list);
        f(name, &t, &recorded[table][name]);
    }
}

#[test]
fn b5_clips_cover_what_juce_covers() {
    observed(CLIPS, "clip_alpha", |name, t, rows| {
        let mut furthest = 0;
        for (y, row) in rows.as_array().unwrap().iter().enumerate() {
            for (x, want) in hex(row.as_str().unwrap()).into_iter().enumerate() {
                let got = u32::from(px(t, x as u32, y as u32)[3]);
                furthest = furthest.max(got.abs_diff(want));
            }
        }
        // Under a move or a scale the clip is exact. Smooth edges depend on how a rasteriser
        // rounds coverage: up to 21 steps apart in the rotated case.
        let allowed = match name {
            "quarter_turn" | "rotated" => 24,
            _ => 0,
        };
        assert!(furthest <= allowed, "{name}: {furthest}");
    });
}

#[test]
fn b5_gradients_have_the_colours_juce_draws() {
    observed(GRADIENTS, "gradients", |name, t, row| {
        let mut furthest = 0;
        // The recorded row is the middle one.
        for (x, want) in hex(row.as_str().unwrap()).into_iter().enumerate() {
            let [r, g, b, a] = px(t, x as u32, t.height() / 2);
            let got = [a, r, g, b].into_iter().zip(want.to_be_bytes());
            furthest = got.map(|(g, w)| g.abs_diff(w)).fold(furthest, u8::max);
        }
        // The other setting is over 30 steps away in the cases that tell them apart.
        assert!(furthest <= 4, "{name}: {furthest}");
    });
}
