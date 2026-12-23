// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B4: what each SVG feature becomes. The documents are in `tests/svg/`.

mod common;

use common::{draw_log, rect, render};
use syrp_drawable::{Drawable, DrawableKind, SvgLoss, SvgOptions};
use syrp_gfx_api::{Cap, FillRule, Join};

macro_rules! svg {
    ($name:literal) => {
        include_bytes!(concat!("svg/", $name, ".svg"))
    };
}

/// Reads a document that loses nothing.
fn lossless(svg: &[u8]) -> Drawable {
    let import = SvgOptions::new().import(svg).unwrap();
    assert_eq!(import.losses(), []);
    import.into_drawable()
}

fn find<'a>(drawable: &'a Drawable, name: &str) -> &'a Drawable {
    drawable.find_by_name(name).unwrap()
}

/// Red, green and blue at the pixel `x`, `y`; the pixel must be opaque.
fn pixel(pixels: &[[u8; 4]], width: usize, x: usize, y: usize) -> [u8; 3] {
    let [r, g, b, a] = pixels[y * width + x];
    assert_eq!(a, 255, "pixel {x},{y}");
    [r, g, b]
}

/// The colour `t` of the way from red to blue.
fn assert_mix(rgb: [u8; 3], t: f32, place: &str) {
    let (red, blue) = (255.0 * (1.0 - t), 255.0 * t);
    let off = (f32::from(rgb[0]) - red)
        .abs()
        .max((f32::from(rgb[2]) - blue).abs());
    assert!(off <= 3.0 && rgb[1] == 0, "{place}: {rgb:?}, not {t}");
}

#[test]
fn b4_groups_become_composites_with_names_transforms_and_opacity() {
    let svg = lossless(svg!("groups"));
    let expected = [
        "transform +10,20 x1,1",
        "layer 0.5",
        "transform +0,0 x2,2",
        "fill 1,2 10x5 ffff0000",
        "pop",
        "fill 0,0 4x4 ff0000ff",
        "pop",
        "pop",
    ];
    assert_eq!(draw_log(&svg), expected);
    let outer = find(&svg, "outer");
    assert_eq!(
        (outer.kind(), outer.opacity()),
        (DrawableKind::Composite, 0.5)
    );
    assert_eq!(
        find(outer, "inner").bounds(),
        Some(rect(2.0, 4.0, 20.0, 10.0))
    );
    assert!(svg.find_by_name("hidden").is_none());
}

#[test]
fn b4_the_document_size_is_the_content_area() {
    let svg = lossless(svg!("viewbox"));
    let area = svg.as_composite().unwrap().content_area();
    assert_eq!(area, Some(rect(0.0, 0.0, 40.0, 20.0)));
    // The square view box is centred, and what is outside of it still shows.
    let expected = [
        "transform +10,0 x2,2",
        "fill 0,0 10x10 ffff0000",
        "fill 12,0 2x2 ff0000ff",
        "pop",
    ];
    assert_eq!(draw_log(&svg), expected);
}

#[test]
fn b4_basic_shapes_become_paths() {
    let svg = lossless(svg!("shapes"));
    for (name, x, y, w, h) in [
        ("rounded", 0.0, 0.0, 20.0, 10.0),
        ("circle", 30.0, 0.0, 20.0, 20.0),
        ("ellipse", 55.0, 5.0, 30.0, 10.0),
        ("line", 0.0, 38.0, 30.0, 4.0),
        ("polygon", 50.0, 30.0, 20.0, 20.0),
        ("polyline", 80.0, 29.5, 10.5, 20.5),
    ] {
        let shape = find(&svg, name);
        assert_eq!(shape.kind(), DrawableKind::Path, "{name}");
        let b = shape.bounds().unwrap();
        let off = [b.x() - x, b.y() - y, b.width() - w, b.height() - h];
        assert!(off.iter().all(|d| d.abs() < 1e-3), "{name}: {b:?}");
    }
    let hit = |x, y| svg.hit_test(syrp_geom::Point::new(x, y));
    assert!(!hit(0.2, 0.2), "the corner is round");
    assert!(hit(40.0, 1.0) && !hit(32.0, 2.0));
}

#[test]
fn b4_paths_keep_their_curves_fill_rules_and_opacity() {
    let svg = lossless(svg!("paths"));
    let rule = |name| {
        find(&svg, name)
            .as_path()
            .unwrap()
            .path()
            .as_view()
            .fill_rule()
    };
    assert_eq!(rule("nonzero"), FillRule::NonZero);
    assert_eq!(rule("evenodd"), FillRule::EvenOdd);
    let hit = |x, y| svg.hit_test(syrp_geom::Point::new(x, y));
    assert!(hit(15.0, 15.0) && !hit(55.0, 15.0), "only one has a hole");
    let bounds = |name| find(&svg, name).bounds().unwrap();
    assert_eq!(bounds("cubic"), rect(0.0, 42.5, 20.0, 7.5));
    assert_eq!(bounds("quad"), rect(30.0, 45.0, 20.0, 5.0));
    let arc = bounds("arc");
    assert!((arc.y() - 50.0).abs() < 0.01 && (arc.height() - 10.0).abs() < 0.01);
    assert!(draw_log(&svg)[3].ends_with("800000ff"));
}

#[test]
fn b4_strokes_keep_their_width_caps_joins_dashes_and_miter_limit() {
    let svg = lossless(svg!("strokes"));
    let stroke = |name| {
        let style = find(&svg, name).as_path().unwrap().style();
        style.stroke().unwrap().as_view()
    };
    let round = stroke("round");
    assert_eq!(
        (round.width(), round.cap(), round.join()),
        (4.0, Cap::Round, Join::Round)
    );
    let square = stroke("square");
    assert_eq!((square.cap(), square.join()), (Cap::Square, Join::Bevel));
    let dashes = stroke("dashes");
    assert_eq!(
        (dashes.dashes(), dashes.dash_offset()),
        (&[6.0, 2.0][..], 1.0)
    );
    let mitre = stroke("mitre");
    assert_eq!((mitre.join(), mitre.miter_limit()), (Join::Miter, 7.0));
    let log = draw_log(&svg);
    assert_eq!(log[3], "stroke 10,70 20x20 w1 80ff0000");
    let stroke_first = [
        "stroke 50,70 20x20 w4 ffff0000",
        "fill 50,70 20x20 ff0000ff",
    ];
    assert_eq!(log[4..], stroke_first);
}

#[test]
fn b4_linear_gradients_follow_their_transform() {
    let pixels = render(&lossless(svg!("linear")), 20, 20);
    let at = |x, y| pixel(&pixels, 20, x, y);
    for x in [0, 7, 19] {
        assert_mix(at(x, 1), (x as f32 + 0.5) / 20.0, "across");
    }
    // Corner to corner of a wide box: the lines of one colour are parallel to its other
    // diagonal, so the colour depends on how far along both sides a pixel is.
    for (x, y) in [(0, 0), (10, 2), (19, 0), (3, 4)] {
        let t = ((x as f32 + 0.5) / 20.0 + (y as f32 + 0.5) / 5.0) / 2.0;
        assert_mix(at(x, 5 + y), t, "diagonal");
    }
    assert_eq!([at(9, 13), at(10, 13)], [[255, 0, 0], [0, 255, 0]]);
}

#[test]
fn b4_radial_gradients_can_be_ellipses_and_rings() {
    let svg = lossless(svg!("radial"));
    let pixels = render(&svg, 40, 20);
    let at = |x, y| pixel(&pixels, 40, x, y);
    let distance = |x: f32, y: f32| x.hypot(y).min(1.0);
    for (x, y) in [(5, 5), (8, 3), (0, 0), (1, 5)] {
        let (dx, dy) = (x as f32 + 0.5 - 5.0, y as f32 + 0.5 - 5.0);
        assert_mix(at(20 + x, y), distance(dx / 5.0, dy / 5.0), "circle");
        let ring = distance(dx / 5.0, dy / 5.0).max(0.5) * 2.0 - 1.0;
        assert_mix(at(5 + x, y), ring, "ring");
    }
    for (x, y) in [(20, 5), (32, 3), (2, 2), (5, 5)] {
        let (dx, dy) = (x as f32 + 0.5 - 20.0, y as f32 + 0.5 - 5.0);
        assert_mix(at(x, 10 + y), distance(dx / 20.0, dy / 5.0), "ellipse");
    }
    assert_eq!(
        find(&svg, "ellipse").bounds(),
        Some(rect(0.0, 10.0, 40.0, 10.0))
    );
}

#[test]
fn b4_an_elliptical_gradient_on_a_stroke_keeps_the_strokes_shape() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20">
        <radialGradient id="g"><stop offset="0" stop-color="red"/>
        <stop offset="1" stop-color="blue"/></radialGradient>
        <rect x="4" y="4" width="32" height="12" fill="lime" stroke="url(#g)" stroke-width="4"/>
        </svg>"#;
    let svg = lossless(svg);
    assert_eq!(svg.bounds(), Some(rect(2.0, 2.0, 36.0, 16.0)));
    let pixels = render(&svg, 40, 20);
    assert_eq!(pixel(&pixels, 40, 20, 10), [0, 255, 0]);
    // Just inside the box's left edge, nearly the last colour.
    assert_mix(pixel(&pixels, 40, 5, 10), 14.5 / 16.0, "stroke");
    assert_eq!(pixels[40 + 1], [0; 4]);
}

#[test]
fn b4_spread_modes_are_written_out_and_too_many_repeats_are_listed() {
    let import = SvgOptions::new().import(svg!("spread")).unwrap();
    assert_eq!(import.losses(), [SvgLoss::GradientSpread]);
    let pixels = render(import.drawable(), 40, 12);
    let at = |x, y| pixel(&pixels, 40, x, y);
    for x in [1, 8, 12, 27, 38] {
        let t = (x as f32 + 0.5) / 10.0;
        assert_mix(at(x, 1), t.fract(), "repeat");
        // The second and the fourth ten pixels run forwards.
        let back = if (x / 10) % 2 == 0 {
            1.0 - t.fract()
        } else {
            t.fract()
        };
        assert_mix(at(x, 4), back, "reflect");
        let ring = (x as f32 + 0.5).hypot(0.5) / 10.0;
        assert_mix(at(x, 10), ring.fract(), "rings");
    }
    assert_eq!(at(39, 7), [0, 0, 255], "the last colour goes on");
}

#[test]
fn b4_unsupported_gradients_become_the_nearest_form_and_are_listed() {
    let import = SvgOptions::new().import(svg!("approximated")).unwrap();
    let losses = [SvgLoss::FocalPoint, SvgLoss::GradientColourSpace];
    assert_eq!(import.losses(), losses);
    let pixels = render(import.drawable(), 20, 10);
    let centre = 0.5f32.hypot(0.5) / 5.0;
    assert_mix(pixel(&pixels, 20, 5, 5), centre, "around the centre");
}

#[test]
fn b4_clip_paths_are_united_nested_and_scaled_to_the_box() {
    let svg = lossless(svg!("clips"));
    let bounds = |name| find(&svg, name).bounds().unwrap();
    assert_eq!(bounds("single"), rect(2.0, 2.0, 4.0, 4.0));
    assert_eq!(bounds("nested"), rect(22.0, 2.0, 2.0, 4.0));
    assert_eq!(bounds("half"), rect(0.0, 20.0, 5.0, 10.0));
    assert!(
        svg.find_by_name("empty").is_none(),
        "nothing of it can show"
    );
    let pixels = render(&svg, 40, 40);
    let shown = |x: usize, y: usize| pixels[y * 40 + x][3] == 255;
    // Both squares and where they overlap, and not the other two corners.
    assert!(shown(11, 1) && shown(15, 5) && shown(19, 9));
    assert!(!shown(18, 1) && !shown(11, 8));
    assert!(shown(23, 3) && !shown(21, 3) && !shown(24, 3));
}

#[test]
fn b4_styles_and_reused_elements_are_resolved() {
    let svg = lossless(svg!("reuse"));
    let expected = [
        "transform +10,0 x1,1",
        "fill 0,0 5x5 ffff0000",
        "pop",
        "clip 0,20 10x10",
        "transform +0,20 x5,5",
        "fill 0,0 2x2 ff000000",
        "pop",
        "pop",
        "fill 30,0 5x5 ff0000ff",
    ];
    assert_eq!(draw_log(&svg), expected);
}

#[test]
fn b4_what_cannot_be_drawn_is_left_out_and_listed() {
    let import = SvgOptions::new().import(svg!("dropped")).unwrap();
    let losses = [
        SvgLoss::Filter,
        SvgLoss::Mask,
        SvgLoss::BlendMode,
        SvgLoss::Pattern,
        SvgLoss::NestedClip,
    ];
    assert_eq!(import.losses(), losses);
    let expected = [
        "fill 0,0 10x10 ffff0000",
        "fill 10,0 10x10 ff00ff00",
        "stroke 20,0 10x10 w1 ff0000ff",
        "clip 30,0 10x10",
        "fill 30,0 10x10 ff000000",
        "pop",
    ];
    assert_eq!(draw_log(import.drawable()), expected);
}
