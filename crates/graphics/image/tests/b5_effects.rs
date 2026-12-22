// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B5: DropShadow, DropShadowEffect and GlowEffect.

use syrp_geom::{Point, Rect};
use syrp_gfx_api::Colour;
use syrp_image::{DropShadow, DropShadowEffect, GlowEffect, Image, ImageEffectFilter, PixelFormat};

fn erf(x: f64) -> f64 {
    // Abramowitz and Stegun 7.1.26, absolute error below 1.5e-7.
    let t = 1.0 / (1.0 + 0.327_591_1 * x.abs());
    let y = 1.0
        - (((((1.061_405_429 * t - 1.453_152_027) * t) + 1.421_413_741) * t - 0.284_496_736) * t
            + 0.254_829_592)
            * t
            * (-x * x).exp();
    y.copysign(x)
}

fn phi(z: f64) -> f64 {
    0.5 * (1.0 + erf(z / std::f64::consts::SQRT_2))
}

/// Alpha (0..255) of a box covering pixels `lo..=hi` blurred by a Gaussian of deviation `sigma`,
/// measured at pixel `p`.
fn axis(p: i32, lo: i32, hi: i32, sigma: f64) -> f64 {
    let c = f64::from(p) + 0.5;
    phi((f64::from(hi) + 1.0 - c) / sigma) - phi((f64::from(lo) - c) / sigma)
}

#[test]
fn b5_hard_square_blur_matches_the_analytic_gaussian_within_two_steps() {
    let radius = 6.0_f32;
    let sigma = f64::from(radius) / 2.0;
    let shadow = DropShadow::new(Colour::BLACK, radius, Point::new(0, 0));
    let layer = shadow
        .render_for_rect(61, 61, Rect::new(20, 20, 21, 21))
        .unwrap();
    let mut worst = 0.0_f64;
    for y in 0..61 {
        for x in 0..61 {
            let expect = 255.0 * axis(x, 20, 40, sigma) * axis(y, 20, 40, sigma);
            let got = f64::from(layer.pixel_at(x, y).to_rgba()[3]);
            worst = worst.max((got - expect).abs());
        }
    }
    assert!(worst <= 2.0, "worst error {worst}");
}

#[test]
fn b5_zero_radius_gives_a_hard_shadow_at_the_offset() {
    let s = DropShadow::new(Colour::from_rgba(255, 0, 0, 255), 0.0, Point::new(2, 1));
    let layer = s.render_for_rect(10, 10, Rect::new(1, 1, 3, 3)).unwrap();
    assert_eq!(layer.pixel_at(3, 2), Colour::from_rgba(255, 0, 0, 255));
    assert_eq!(layer.pixel_at(2, 2), Colour::TRANSPARENT);
    assert_eq!(layer.pixel_at(6, 4), Colour::TRANSPARENT);
}

#[test]
fn b5_colour_alpha_is_the_shadow_opacity() {
    let s = DropShadow::new(Colour::from_rgba(0, 0, 0, 128), 0.0, Point::new(0, 0));
    let layer = s.render_for_rect(4, 4, Rect::new(0, 0, 4, 4)).unwrap();
    assert_eq!(layer.pixel_at(1, 1).to_rgba()[3], 128);
}

#[test]
fn b5_render_for_image_follows_the_alpha_of_the_image() {
    let mut img = Image::new(PixelFormat::Argb, 9, 9, true).unwrap();
    img.set_pixel_at(4, 4, Colour::from_rgba(10, 200, 30, 255));
    let s = DropShadow::new(Colour::BLACK, 0.0, Point::new(0, 0));
    let layer = s.render_for_image(&img).unwrap();
    assert_eq!(layer.pixel_at(4, 4), Colour::BLACK);
    assert_eq!(layer.pixel_at(3, 4), Colour::TRANSPARENT);
    let rgb = Image::new(PixelFormat::Rgb, 3, 3, true).unwrap();
    assert_eq!(
        s.render_for_image(&rgb).unwrap().pixel_at(1, 1),
        Colour::BLACK
    );
    assert!(s.render_for_image(&Image::null()).is_err());
}

#[test]
fn b5_huge_and_odd_radii_do_not_panic() {
    for r in [f32::NAN, -5.0, 0.4, 1e9, f32::INFINITY] {
        let s = DropShadow::new(Colour::BLACK, r, Point::new(1, 1));
        let layer = s.render_for_rect(5, 5, Rect::new(1, 1, 2, 2)).unwrap();
        assert_eq!(layer.width(), 5);
    }
}

#[test]
fn b5_drop_shadow_effect_draws_the_image_over_its_shadow() {
    let mut img = Image::new(PixelFormat::Argb, 12, 12, true).unwrap();
    img.clear(Rect::new(2, 2, 3, 3), Colour::WHITE);
    let fx = DropShadowEffect::new(DropShadow::new(Colour::BLACK, 0.0, Point::new(2, 2)));
    fx.apply(&mut img, 1.0, 1.0);
    assert_eq!(img.pixel_at(3, 3), Colour::WHITE, "the image stays on top");
    assert_eq!(
        img.pixel_at(5, 5),
        Colour::BLACK,
        "the shadow shows where the image is clear"
    );
    assert_eq!(img.pixel_at(8, 8), Colour::TRANSPARENT);
}

#[test]
fn b5_scale_factor_scales_radius_and_offset() {
    let mut img = Image::new(PixelFormat::Argb, 20, 20, true).unwrap();
    img.set_pixel_at(3, 3, Colour::WHITE);
    DropShadowEffect::new(DropShadow::new(Colour::BLACK, 0.0, Point::new(2, 2)))
        .apply(&mut img, 2.0, 1.0);
    assert_eq!(img.pixel_at(7, 7), Colour::BLACK);
    assert_eq!(img.pixel_at(5, 5), Colour::TRANSPARENT);
}

#[test]
fn b5_alpha_fades_the_whole_result() {
    let mut img = Image::new(PixelFormat::Argb, 4, 4, true).unwrap();
    img.clear(img.bounds(), Colour::WHITE);
    DropShadowEffect::default().apply(&mut img, 1.0, 0.5);
    assert_eq!(img.pixel_at(1, 1).to_rgba()[3], 128);
    DropShadowEffect::default().apply(&mut img, 1.0, f32::NAN.max(0.0));
    assert_eq!(img.pixel_at(1, 1), Colour::TRANSPARENT);
}

#[test]
fn b5_effects_leave_null_and_rgb_images_alone() {
    let mut n = Image::null();
    DropShadowEffect::default().apply(&mut n, 1.0, 1.0);
    assert!(n.is_null());
    let mut rgb = Image::new(PixelFormat::Rgb, 4, 4, true).unwrap();
    rgb.clear(rgb.bounds(), Colour::from_rgba(9, 8, 7, 255));
    GlowEffect::new(Colour::WHITE, 3.0).apply(&mut rgb, 1.0, 1.0);
    assert_eq!(rgb.pixel_at(0, 0), Colour::from_rgba(9, 8, 7, 255));
}

#[test]
fn b5_glow_surrounds_the_image_without_an_offset() {
    let mut img = Image::new(PixelFormat::Argb, 21, 21, true).unwrap();
    img.clear(Rect::new(9, 9, 3, 3), Colour::WHITE);
    GlowEffect::new(Colour::from_rgba(255, 200, 0, 255), 4.0).apply(&mut img, 1.0, 1.0);
    assert_eq!(img.pixel_at(10, 10), Colour::WHITE);
    let left = img.pixel_at(7, 10).to_rgba();
    let right = img.pixel_at(13, 10).to_rgba();
    assert!(
        left[3] > 0 && left[3] == right[3],
        "symmetric: {left:?} {right:?}"
    );
    assert!(left[0] > left[2], "glow is in the glow colour");
    let far = img.pixel_at(0, 0).to_rgba()[3];
    assert!(far < left[3]);
}
