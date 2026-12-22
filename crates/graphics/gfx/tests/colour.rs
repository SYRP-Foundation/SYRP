//! B1-B3: colour behaviour, text forms and the named colours.

use proptest::prelude::*;
use syrp_error::Diagnostic;
use syrp_gfx::{ColourError, ColourExt, colour_from_name, colours};
use syrp_gfx_api::Colour;

fn close(a: u8, b: u8) -> bool {
    a.abs_diff(b) <= 1
}

#[test]
fn b1_constructors_clamp_and_set_alpha() {
    assert_eq!(Colour::from_rgb(1, 2, 3).argb(), 0xff01_0203);
    assert_eq!(
        Colour::from_float_rgba(-1.0, 2.0, f32::NAN, 0.5).argb(),
        0x8000_ff00
    );
    assert_eq!(Colour::from_rgb_float_alpha(9, 9, 9, 2.0).alpha(), 255);
    assert_eq!(Colour::grey_level(0.0), Colour::BLACK);
}

#[test]
fn b1_hsb_and_hsl_primaries() {
    assert_eq!(Colour::from_hsb(0.0, 1.0, 1.0, 1.0), colours::RED);
    assert_eq!(Colour::from_hsb(2.0 / 3.0, 1.0, 1.0, 1.0), colours::BLUE);
    assert_eq!(Colour::from_hsl(1.0 / 3.0, 1.0, 0.5, 1.0), colours::LIME);
    assert_eq!(Colour::from_hsl(0.5, 0.0, 1.0, 1.0), colours::WHITE);
    let (h, s, v) = colours::LIME.hsb();
    assert!((h - 1.0 / 3.0).abs() < 1e-6 && s == 1.0 && v == 1.0);
    assert_eq!(colours::RED.hsl(), (0.0, 1.0, 0.5));
}

#[test]
fn b1_accessors_and_flags() {
    let c = Colour::from_argb(0x8040_80c0);
    assert_eq!(
        [c.alpha(), c.red(), c.green(), c.blue()],
        [0x80, 0x40, 0x80, 0xc0]
    );
    assert!((c.float_alpha() - 128.0 / 255.0).abs() < 1e-6);
    assert!(Colour::BLACK.is_opaque() && !c.is_opaque() && Colour::TRANSPARENT.is_transparent());
}

#[test]
fn b1_alpha_operations() {
    assert_eq!(colours::RED.with_alpha(0.5).alpha(), 128);
    assert_eq!(colours::RED.with_alpha_u8(7).alpha(), 7);
    assert_eq!(
        colours::RED
            .with_alpha(0.5)
            .with_multiplied_alpha(0.5)
            .alpha(),
        64
    );
    assert_eq!(colours::RED.with_multiplied_alpha(-3.0).alpha(), 0);
}

#[test]
fn b1_with_components_keep_alpha() {
    let c = colours::RED.with_alpha_u8(77);
    assert_eq!(c.with_hue(1.0 / 3.0).alpha(), 77);
    assert_eq!(c.with_hue(1.0 / 3.0).with_alpha_u8(255), colours::LIME);
    assert_eq!(c.with_saturation(0.0).alpha(), 77);
    assert_eq!(c.with_brightness(0.0).alpha(), 77);
    assert_eq!(c.with_lightness(1.0).alpha(), 77);
    assert_eq!(colours::RED.with_rotated_hue(1.0 / 3.0), colours::LIME);
    assert_eq!(colours::RED.with_rotated_hue(-1.0 / 3.0), colours::BLUE);
}

#[test]
fn b1_brighter_and_darker_syrp_choice() {
    assert_eq!(colours::GREY.brighter(0.0), colours::GREY);
    assert_eq!(colours::GREY.darker(0.0), colours::GREY);
    // 128/255 darkened by 0.4 is 128/255 / 1.4 = 0.3585 -> 91.
    assert_eq!(colours::GREY.darker(0.4).red(), 91);
    // 1 - (1 - 128/255) / 1.4 = 0.6439 -> 164.
    assert_eq!(colours::GREY.brighter(0.4).red(), 164);
    assert_eq!(colours::BLACK.darker(5.0), colours::BLACK);
    assert_eq!(colours::WHITE.brighter(5.0), colours::WHITE);
    assert_eq!(colours::GREY.brighter(-1.0), colours::GREY);
}

#[test]
fn b1_contrasting_documented_cases() {
    assert_eq!(colours::BLACK.contrasting(1.0), colours::WHITE);
    assert_eq!(colours::WHITE.contrasting(1.0), colours::BLACK);
    let a_little = colours::BLACK.contrasting(0.1);
    assert!(a_little.perceived_brightness() > 0.0 && a_little.perceived_brightness() < 0.2);
    assert_eq!(colours::BLACK.contrasting(0.0), colours::BLACK);
}

#[test]
fn b1_contrasting_with_target_syrp_choice() {
    let me = colours::BLACK;
    let got = me.contrasting_with(colours::GREY, 0.8);
    assert!(got.perceived_brightness() - me.perceived_brightness() >= 0.79);
    // Already far enough: unchanged.
    assert_eq!(me.contrasting_with(colours::WHITE, 0.5), colours::WHITE);
    // Impossible contrast goes as far as it can: against mid grey, 0.9 is out of reach either way.
    let far = colours::GREY.contrasting_with(colours::GREY, 0.9);
    assert!(far == Colour::WHITE || far == Colour::BLACK);
    // Alpha of the target is kept.
    assert_eq!(
        me.contrasting_with(colours::GREY.with_alpha_u8(9), 0.8)
            .alpha(),
        9
    );
}

#[test]
fn b1_contrasting_both_syrp_choice() {
    assert_eq!(
        Colour::contrasting_both(colours::BLACK, colours::GREY),
        colours::WHITE
    );
    assert_eq!(
        Colour::contrasting_both(colours::WHITE, colours::GREY),
        colours::BLACK
    );
    assert_eq!(
        Colour::contrasting_both(colours::BLACK, colours::WHITE),
        colours::GREY
    );
}

#[test]
fn b1_interpolated_and_overlaid_syrp_choice() {
    assert_eq!(
        colours::BLACK.interpolated_with(colours::WHITE, 0.0),
        colours::BLACK
    );
    assert_eq!(
        colours::BLACK.interpolated_with(colours::WHITE, 1.0),
        colours::WHITE
    );
    assert_eq!(
        colours::BLACK.interpolated_with(colours::WHITE, 0.5).argb(),
        0xff80_8080
    );
    assert_eq!(
        colours::BLACK.interpolated_with(colours::WHITE, 7.0),
        colours::WHITE
    );
    assert_eq!(colours::WHITE.overlaid_with(colours::RED), colours::RED);
    assert_eq!(
        colours::WHITE.overlaid_with(Colour::TRANSPARENT),
        colours::WHITE
    );
    assert_eq!(
        Colour::TRANSPARENT.overlaid_with(Colour::TRANSPARENT),
        Colour::TRANSPARENT
    );
    let half = colours::WHITE.overlaid_with(colours::BLACK.with_alpha_u8(128));
    assert_eq!(half.alpha(), 255);
    assert_eq!(half.red(), 127);
}

#[test]
fn b1_greyscale_keeps_alpha_and_perceived_order_syrp_choice() {
    assert_eq!(colours::WHITE.greyscale(), colours::WHITE);
    assert!(colours::LIME.perceived_brightness() > colours::RED.perceived_brightness());
    assert!(colours::RED.perceived_brightness() > colours::BLUE.perceived_brightness());
    let g = colours::RED.with_alpha_u8(40).greyscale();
    assert_eq!((g.red(), g.alpha()), (g.green(), 40));
    assert_eq!(g.red(), 76);
}

proptest! {
    #[test]
    fn b1_hsb_round_trip_within_a_step(r in 0u8..=255, g in 0u8..=255, b in 0u8..=255) {
        let c = Colour::from_rgb(r, g, b);
        let (h, s, v) = c.hsb();
        let back = Colour::from_hsb(h, s, v, 1.0);
        prop_assert!(close(back.red(), r) && close(back.green(), g) && close(back.blue(), b));
    }

    #[test]
    fn b1_hsl_round_trip_within_a_step(r in 0u8..=255, g in 0u8..=255, b in 0u8..=255) {
        let c = Colour::from_rgb(r, g, b);
        let (h, s, l) = c.hsl();
        let back = Colour::from_hsl(h, s, l, 1.0);
        prop_assert!(close(back.red(), r) && close(back.green(), g) && close(back.blue(), b));
    }

    #[test]
    fn b1_operations_stay_in_range(argb in any::<u32>(), x in -4.0f32..4.0, y in -4.0f32..4.0) {
        let c = Colour::from_argb(argb);
        let (h, s, v) = c.hsb();
        prop_assert!((0.0..=1.0).contains(&h) && (0.0..=1.0).contains(&s) && (0.0..=1.0).contains(&v));
        let (h, s, l) = c.hsl();
        prop_assert!((0.0..=1.0).contains(&h) && (0.0..=1.0).contains(&s) && (0.0..=1.0).contains(&l));
        let p = c.perceived_brightness();
        prop_assert!((0.0..=1.0).contains(&p));
        // Every operation returns a colour (no panic) and the brightness ones respect their sign.
        let _ = (c.brighter(x), c.darker(x), c.contrasting(x), c.with_hue(x), c.with_saturation(x));
        let _ = (c.with_brightness(x), c.with_lightness(x), c.with_rotated_hue(x), c.with_alpha(x));
        let _ = (c.with_multiplied_alpha(x), c.interpolated_with(Colour::from_argb(!argb), y));
        let _ = (c.contrasting_with(Colour::from_argb(!argb), x), c.overlaid_with(Colour::from_argb(!argb)));
        prop_assert!(c.darker(x.abs()).brightness() <= c.brightness() + 1.0 / 255.0);
        prop_assert!(c.brighter(x.abs()).brightness() >= c.brightness() - 1.0 / 255.0);
        prop_assert_eq!(c.with_hue(x).alpha(), c.alpha());
    }

    #[test]
    fn b1_contrasting_with_meets_the_minimum_or_the_limit(argb in any::<u32>(), t in any::<u32>(), m in 0.0f32..1.0) {
        let (me, target) = (Colour::from_argb(argb), Colour::from_argb(t));
        let got = me.contrasting_with(target, m);
        let diff = (got.perceived_brightness() - me.perceived_brightness()).abs();
        let reachable = me.perceived_brightness().max(1.0 - me.perceived_brightness());
        prop_assert!(diff >= m.min(reachable) - 0.01);
    }
}

#[test]
fn b2_string_round_trip_and_display() {
    let c = Colour::from_argb(0x80ab_cdef);
    assert_eq!(c.to_string_hex(), "80abcdef");
    assert_eq!(Colour::from_string(&c.to_string_hex()), Ok(c));
    assert_eq!(Colour::from_string("80ABCDEF"), Ok(c));
    assert_eq!(c.to_display_string(false), "ABCDEF");
    assert_eq!(c.to_display_string(true), "80ABCDEF");
    assert_eq!(Colour::TRANSPARENT.to_string_hex(), "00000000");
}

#[test]
fn b2_strict_parse_errors_are_coded() {
    let e = Colour::from_string("abc").unwrap_err();
    assert_eq!(e, ColourError::BadLength(3));
    assert_eq!(e.code().as_str(), "SYRP-GFX-0100");
    let e = Colour::from_string("#ff00ff0").unwrap_err();
    assert_eq!(e, ColourError::BadDigit);
    assert_eq!(e.code().as_str(), "SYRP-GFX-0101");
    assert_eq!(
        Colour::from_string("").unwrap_err(),
        ColourError::BadLength(0)
    );
    assert!(Colour::from_string("ff00ff0é").is_err());
    assert!(!e.to_string().is_empty());
}

#[test]
fn b2_lenient_parse_syrp_choice() {
    assert_eq!(Colour::from_string_lenient("ff").argb(), 0xff);
    assert_eq!(
        Colour::from_string_lenient("  80ABCDEFgg").argb(),
        0x80ab_cdef
    );
    assert_eq!(Colour::from_string_lenient("123456789").argb(), 0x1234_5678);
    assert_eq!(Colour::from_string_lenient("").argb(), 0);
    assert_eq!(Colour::from_string_lenient("zz").argb(), 0);
}

#[test]
fn b2_colour_from_name_uses_default_for_unknown() {
    assert_eq!(
        colour_from_name("cornflowerblue", Colour::BLACK),
        colours::CORNFLOWERBLUE
    );
    assert_eq!(
        colour_from_name("CORNFLOWERBLUE", Colour::BLACK),
        colours::CORNFLOWERBLUE
    );
    assert_eq!(colour_from_name("nope", colours::RED), colours::RED);
}

#[test]
fn b2_error_codes_are_catalogued() {
    let toml = include_str!("../../../../errors/gfx.toml");
    for code in ["SYRP-GFX-0100", "SYRP-GFX-0101"] {
        assert!(
            toml.lines()
                .any(|l| l.trim() == format!("code = \"{code}\"")),
            "{code}"
        );
    }
}

#[test]
fn b3_every_name_round_trips_through_b2() {
    for (name, c) in colours::ALL {
        assert_eq!(Colour::from_string(&c.to_string_hex()), Ok(c), "{name}");
    }
}
