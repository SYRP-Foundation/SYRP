// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1: images, pixel formats, bitmap access and copy-on-write.

use proptest::prelude::*;
use syrp_error::Diagnostic;
use syrp_geom::Rect;
use syrp_gfx_api::Colour;
use syrp_image::{Image, ImageError, PixelAlpha, PixelArgb, PixelFormat, PixelRgb};

fn img(f: PixelFormat, w: u32, h: u32) -> Image {
    Image::new(f, w, h, true).unwrap()
}

#[test]
fn b1_zero_sizes_are_a_coded_error() {
    for (w, h) in [(0, 5), (5, 0), (0, 0)] {
        let e = Image::new(PixelFormat::Argb, w, h, true).unwrap_err();
        assert_eq!(e.code().as_str(), "SYRP-IMAGE-0001");
    }
}

#[test]
fn b1_huge_sizes_fail_before_allocating() {
    for (w, h) in [(u32::MAX, u32::MAX), (1 << 20, 1 << 20), (1 << 30, 1)] {
        let e = Image::new(PixelFormat::Argb, w, h, true).unwrap_err();
        assert!(matches!(e, ImageError::TooLarge { .. }));
        assert_eq!(e.code().as_str(), "SYRP-IMAGE-0002");
    }
}

#[test]
fn b1_geometry_and_null() {
    let i = img(PixelFormat::Rgb, 7, 3);
    assert_eq!(
        (i.width(), i.height(), i.format()),
        (7, 3, Some(PixelFormat::Rgb))
    );
    assert_eq!(i.bounds(), Rect::new(0, 0, 7, 3));
    let n = Image::null();
    assert!(n.is_null() && n.bounds().is_empty() && n.format().is_none());
    assert_eq!(n.pixel_at(0, 0), Colour::TRANSPARENT);
}

#[test]
fn b1_argb_pixels_are_premultiplied() {
    let mut i = img(PixelFormat::Argb, 2, 2);
    i.set_pixel_at(1, 0, Colour::from_rgba(255, 128, 0, 128));
    // A straight colour comes back within one step; the stored bytes are the premultiplied ones.
    let back = i.pixel_at(1, 0).to_rgba();
    assert_eq!(back[3], 128);
    assert!(back[0].abs_diff(255) <= 1 && back[1].abs_diff(128) <= 1);
    assert_eq!(
        PixelArgb::from_colour(i.pixel_at(1, 0)).bytes(),
        [128, 64, 0, 128]
    );
    assert_eq!(i.pixel_at(0, 0), Colour::TRANSPARENT);
}

#[test]
fn b1_rgb_has_no_alpha_and_single_channel_is_alpha_only() {
    let mut rgb = img(PixelFormat::Rgb, 1, 1);
    rgb.set_pixel_at(0, 0, Colour::from_rgba(10, 20, 30, 255));
    assert_eq!(rgb.pixel_at(0, 0), Colour::from_rgba(10, 20, 30, 255));
    let mut a = img(PixelFormat::SingleChannel, 1, 1);
    a.set_pixel_at(0, 0, Colour::from_rgba(10, 20, 30, 99));
    assert_eq!(a.pixel_at(0, 0), Colour::from_rgba(0, 0, 0, 99));
    assert!(PixelFormat::Argb.has_alpha() && PixelFormat::SingleChannel.has_alpha());
    assert!(!PixelFormat::Rgb.has_alpha());
}

#[test]
fn b1_pixel_access_outside_is_safe() {
    let mut i = img(PixelFormat::Argb, 2, 2);
    i.set_pixel_at(-1, 0, Colour::WHITE);
    i.set_pixel_at(2, 2, Colour::WHITE);
    assert_eq!(i.pixel_at(-1, 0), Colour::TRANSPARENT);
    assert_eq!(i.pixel_at(2, 2), Colour::TRANSPARENT);
}

#[test]
fn b1_clear_fills_only_the_clipped_rect() {
    let mut i = img(PixelFormat::Argb, 4, 4);
    i.clear(Rect::new(-2, -2, 4, 4), Colour::WHITE);
    assert_eq!(i.pixel_at(1, 1), Colour::WHITE);
    assert_eq!(i.pixel_at(2, 2), Colour::TRANSPARENT);
    i.clear(Rect::new(10, 10, 2, 2), Colour::WHITE);
}

#[test]
fn b1_multiply_alpha_keeps_the_straight_colour() {
    let mut i = img(PixelFormat::Argb, 2, 1);
    i.set_pixel_at(0, 0, Colour::from_rgba(200, 100, 50, 255));
    i.set_pixel_at(1, 0, Colour::from_rgba(200, 100, 50, 255));
    i.multiply_alpha_at(0, 0, 0.5);
    let c = i.pixel_at(0, 0).to_rgba();
    assert_eq!(c[3], 128);
    assert!(c[0].abs_diff(200) <= 1 && c[1].abs_diff(100) <= 1 && c[2].abs_diff(50) <= 1);
    assert_eq!(i.pixel_at(1, 0).to_rgba()[3], 255);
    i.multiply_all_alphas(0.0);
    assert_eq!(i.pixel_at(1, 0), Colour::TRANSPARENT);
    i.multiply_all_alphas(f32::NAN);
    i.multiply_all_alphas(-3.0);
}

#[test]
fn b1_multiply_alpha_leaves_rgb_alone() {
    let mut i = img(PixelFormat::Rgb, 1, 1);
    i.set_pixel_at(0, 0, Colour::WHITE);
    i.multiply_all_alphas(0.0);
    assert_eq!(i.pixel_at(0, 0), Colour::WHITE);
}

#[test]
fn b1_copies_share_pixel_data_until_written() {
    let mut a = img(PixelFormat::Argb, 2, 2);
    let b = a.clone();
    assert!(a.shares_data_with(&b) && a.is_shared());
    a.set_pixel_at(0, 0, Colour::WHITE);
    assert!(!a.shares_data_with(&b) && !a.is_shared());
    assert_eq!(b.pixel_at(0, 0), Colour::TRANSPARENT);
}

#[test]
fn b1_duplicate_if_shared_makes_a_private_copy() {
    let mut a = img(PixelFormat::Rgb, 2, 2);
    let b = a.clone();
    a.duplicate_if_shared();
    assert!(!a.shares_data_with(&b));
    let before = a.clone();
    let mut c = a.clone();
    c.duplicate_if_shared();
    assert!(a.shares_data_with(&before));
}

#[test]
fn b1_data_id_follows_the_pixel_data() {
    let mut a = img(PixelFormat::Argb, 2, 2);
    let b = a.clone();
    assert_eq!(a.data_id(), b.data_id());
    a.set_pixel_at(0, 0, Colour::WHITE);
    assert_ne!(a.data_id(), b.data_id());
    assert_eq!(Image::null().data_id(), None);
}

#[test]
fn b1_pixel_views() {
    let p = PixelArgb::from_colour(Colour::from_rgba(255, 128, 0, 128));
    assert_eq!(p.bytes(), [128, 64, 0, 128]);
    assert_eq!((p.red(), p.green(), p.blue(), p.alpha()), (128, 64, 0, 128));
    assert_eq!(
        PixelRgb::from_colour(Colour::from_rgba(1, 2, 3, 255)).bytes(),
        [1, 2, 3]
    );
    assert_eq!(
        PixelAlpha::from_alpha(5).to_colour(),
        Colour::from_rgba(0, 0, 0, 5)
    );
}

proptest! {
    #[test]
    fn b1_premultiplied_pixels_round_trip_within_one_step(
        a in 1u8..=255, r in 0u8..=255, g in 0u8..=255, b in 0u8..=255
    ) {
        // Any stored premultiplied pixel has each channel <= alpha.
        let px = [r.min(a), g.min(a), b.min(a), a];
        let straight = PixelArgb::from_bytes(px).to_colour();
        let again = PixelArgb::from_colour(straight).bytes();
        for k in 0..4 {
            prop_assert!(again[k].abs_diff(px[k]) <= 1, "{px:?} -> {again:?}");
        }
    }

    #[test]
    fn b1_straight_colours_round_trip_within_one_step_when_alpha_is_high(
        a in 128u8..=255, r in 0u8..=255, g in 0u8..=255, b in 0u8..=255
    ) {
        let c = Colour::from_rgba(r, g, b, a);
        let back = PixelArgb::from_colour(c).to_colour().to_rgba();
        for (x, y) in c.to_rgba().iter().zip(back) {
            prop_assert!(x.abs_diff(y) <= 1);
        }
    }
}
