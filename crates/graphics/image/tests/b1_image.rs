// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1: images, pixel formats, bitmap access and copy-on-write.

use proptest::prelude::*;
use syrp_error::Diagnostic;
use syrp_geom::Rect;
use syrp_gfx_api::{Colour, ResamplingQuality};
use syrp_image::{
    BitmapAccess, BitmapData, Image, ImageError, PixelAlpha, PixelArgb, PixelFormat, PixelRgb,
};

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
fn b1_argb_is_stored_premultiplied_rgba_top_row_first() {
    let mut i = img(PixelFormat::Argb, 2, 2);
    i.set_pixel_at(1, 0, Colour::from_rgba(255, 128, 0, 128));
    let b = BitmapData::read(&i, i.bounds()).unwrap();
    assert_eq!(b.line(0), &[0, 0, 0, 0, 128, 64, 0, 128]);
    assert_eq!(b.line(1), &[0; 8]);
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
fn b1_desaturate_makes_grey_and_keeps_alpha() {
    let mut i = img(PixelFormat::Argb, 1, 1);
    i.set_pixel_at(0, 0, Colour::from_rgba(255, 0, 0, 255));
    i.desaturate();
    let [r, g, b, a] = i.pixel_at(0, 0).to_rgba();
    assert!(r == g && g == b && a == 255 && r > 0 && r < 255);
    let mut s = img(PixelFormat::SingleChannel, 1, 1);
    s.set_pixel_at(0, 0, Colour::WHITE);
    s.desaturate();
    assert_eq!(s.pixel_at(0, 0).to_rgba()[3], 255);
}

#[test]
fn b1_conversions_round_trip_where_lossless() {
    let mut a = img(PixelFormat::Argb, 3, 1);
    for (x, al) in [(0, 255u8), (1, 128), (2, 0)] {
        a.set_pixel_at(x, 0, Colour::from_rgba(90, 160, 30, al));
    }
    let same = a.converted_to_format(PixelFormat::Argb);
    assert!(same.shares_data_with(&a));
    // Opaque Argb <-> Rgb is lossless.
    let mut op = img(PixelFormat::Argb, 2, 1);
    op.set_pixel_at(0, 0, Colour::from_rgba(1, 2, 3, 255));
    op.set_pixel_at(1, 0, Colour::from_rgba(250, 251, 252, 255));
    let back = op
        .converted_to_format(PixelFormat::Rgb)
        .converted_to_format(PixelFormat::Argb);
    assert_eq!(back.pixel_at(0, 0), op.pixel_at(0, 0));
    assert_eq!(back.pixel_at(1, 0), op.pixel_at(1, 0));
    // Argb -> single -> Argb keeps alpha only.
    let s = a.converted_to_format(PixelFormat::SingleChannel);
    assert_eq!(s.pixel_at(1, 0).to_rgba()[3], 128);
    assert_eq!(
        s.converted_to_format(PixelFormat::Argb).pixel_at(1, 0),
        Colour::from_rgba(0, 0, 0, 128)
    );
    // Single -> Argb -> Single is lossless.
    assert_eq!(
        s.converted_to_format(PixelFormat::Argb)
            .converted_to_format(PixelFormat::SingleChannel)
            .pixel_at(0, 0),
        s.pixel_at(0, 0)
    );
    assert!(
        Image::null()
            .converted_to_format(PixelFormat::Rgb)
            .is_null()
    );
}

#[test]
fn b1_clipped_copies_a_region() {
    let mut i = img(PixelFormat::Argb, 4, 4);
    i.set_pixel_at(2, 1, Colour::WHITE);
    let c = i.clipped(Rect::new(2, 1, 5, 5)).unwrap();
    assert_eq!((c.width(), c.height()), (2, 3));
    assert_eq!(c.pixel_at(0, 0), Colour::WHITE);
    assert!(!c.shares_data_with(&i));
    let e = i.clipped(Rect::new(9, 9, 2, 2)).unwrap_err();
    assert_eq!(e.code().as_str(), "SYRP-IMAGE-0003");
    assert_eq!(
        Image::null().clipped(Rect::new(0, 0, 1, 1)).unwrap_err(),
        ImageError::NullImage
    );
}

#[test]
fn b1_rescaled_sizes_and_flat_colour() {
    let mut i = img(PixelFormat::Argb, 4, 4);
    i.clear(i.bounds(), Colour::from_rgba(200, 100, 50, 255));
    for q in [
        ResamplingQuality::Low,
        ResamplingQuality::Medium,
        ResamplingQuality::High,
    ] {
        for (w, h) in [(1, 1), (2, 3), (9, 7)] {
            let r = i.rescaled(w, h, q).unwrap();
            assert_eq!((r.width(), r.height()), (w, h));
            assert_eq!(
                r.pixel_at(0, 0),
                Colour::from_rgba(200, 100, 50, 255),
                "{q:?}"
            );
            assert_eq!(
                r.pixel_at(w as i32 - 1, h as i32 - 1),
                Colour::from_rgba(200, 100, 50, 255),
                "{q:?}"
            );
        }
    }
    assert!(i.rescaled(0, 4, ResamplingQuality::Low).is_err());
    assert!(
        Image::null()
            .rescaled(2, 2, ResamplingQuality::Low)
            .is_err()
    );
}

#[test]
fn b1_rescaled_low_is_nearest_and_medium_blends() {
    let mut i = img(PixelFormat::Rgb, 2, 1);
    i.set_pixel_at(1, 0, Colour::WHITE);
    let low = i.rescaled(4, 1, ResamplingQuality::Low).unwrap();
    assert_eq!(low.pixel_at(1, 0), Colour::BLACK.with_alpha_255());
    assert_eq!(low.pixel_at(2, 0), Colour::WHITE);
    let med = i.rescaled(4, 1, ResamplingQuality::Medium).unwrap();
    let mid = med.pixel_at(1, 0).to_rgba()[0];
    assert!(mid > 0 && mid < 255);
}

trait Opaque {
    fn with_alpha_255(self) -> Colour;
}
impl Opaque for Colour {
    fn with_alpha_255(self) -> Colour {
        let [r, g, b, _] = self.to_rgba();
        Colour::from_rgba(r, g, b, 255)
    }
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
fn b1_bitmap_data_write_copies_shared_data_first() {
    let mut a = img(PixelFormat::Argb, 4, 4);
    let b = a.clone();
    {
        let mut bits =
            BitmapData::write(&mut a, Rect::new(1, 1, 2, 2), BitmapAccess::WriteOnly).unwrap();
        assert!(bits.set_pixel(0, 0, Colour::WHITE));
        assert!(!bits.set_pixel(2, 0, Colour::WHITE));
    }
    assert_eq!(a.pixel_at(1, 1), Colour::WHITE);
    assert_eq!(b.pixel_at(1, 1), Colour::TRANSPARENT);
}

#[test]
fn b1_bitmap_data_strides_and_lines() {
    for (f, bpp) in [
        (PixelFormat::Argb, 4),
        (PixelFormat::Rgb, 3),
        (PixelFormat::SingleChannel, 1),
    ] {
        let i = img(f, 5, 4);
        let b = BitmapData::read(&i, Rect::new(1, 2, 3, 2)).unwrap();
        assert_eq!((b.width(), b.height(), b.format()), (3, 2, f));
        assert_eq!((b.pixel_stride(), b.line_stride()), (bpp, 5 * bpp));
        assert_eq!(b.line(1).len(), 3 * bpp);
    }
}

#[test]
fn b1_bitmap_data_read_only_refuses_writes() {
    let i = img(PixelFormat::Argb, 2, 2);
    let mut b = BitmapData::read(&i, i.bounds()).unwrap();
    assert!(b.line_mut(0).is_none() && !b.set_pixel(0, 0, Colour::WHITE));
    let mut j = i.clone();
    let bounds = j.bounds();
    let mut r = BitmapData::write(&mut j, bounds, BitmapAccess::ReadOnly).unwrap();
    assert!(r.line_mut(0).is_none());
}

#[test]
fn b1_bitmap_data_rejects_bad_rects_and_null() {
    let i = img(PixelFormat::Argb, 4, 4);
    for r in [
        Rect::new(3, 3, 2, 2),
        Rect::new(-1, 0, 2, 2),
        Rect::new(0, 0, 0, 2),
    ] {
        let e = BitmapData::read(&i, r).err().unwrap();
        assert_eq!(e.code().as_str(), "SYRP-IMAGE-0003");
    }
    let n = Image::null();
    assert_eq!(
        BitmapData::read(&n, Rect::new(0, 0, 1, 1))
            .err()
            .unwrap()
            .code()
            .as_str(),
        "SYRP-IMAGE-0004"
    );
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

    #[test]
    fn b1_opaque_conversions_round_trip(w in 1u32..6, h in 1u32..6, seed in any::<u32>()) {
        let mut i = Image::new(PixelFormat::Argb, w, h, true).unwrap();
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let s = seed.wrapping_mul(2654435761).wrapping_add((y * 31 + x) as u32 * 40503);
                i.set_pixel_at(x, y, Colour::from_rgba(s as u8, (s >> 8) as u8, (s >> 16) as u8, 255));
            }
        }
        let back = i.converted_to_format(PixelFormat::Rgb).converted_to_format(PixelFormat::Argb);
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                prop_assert_eq!(back.pixel_at(x, y), i.pixel_at(x, y));
            }
        }
    }
}
