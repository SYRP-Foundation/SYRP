// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B4: ImageCache and ImageConvolutionKernel.

use std::sync::Arc;

use syrp_geom::Rect;
use syrp_gfx_api::Colour;
use syrp_image::{
    Image, ImageCache, ImageConvolutionKernel, ImageFormat, ManualClock, PixelFormat, PngFormat,
};

fn png_bytes(w: u32) -> Vec<u8> {
    let mut i = Image::new(PixelFormat::Argb, w, w, true).unwrap();
    i.set_pixel_at(0, 0, Colour::WHITE);
    let mut out = Vec::new();
    PngFormat.encode(&i, &mut out).unwrap();
    out
}

fn cache() -> (Arc<ManualClock>, ImageCache) {
    let clock = Arc::new(ManualClock::new());
    (clock.clone(), ImageCache::with_clock(clock))
}

#[test]
fn b4_same_bytes_decode_once() {
    let (_, c) = cache();
    let bytes = png_bytes(3);
    let a = c.get_from_bytes(&bytes).unwrap();
    let b = c.get_from_bytes(&bytes).unwrap();
    assert!(a.shares_data_with(&b));
    assert_eq!(c.len(), 1);
    let other = c.get_from_bytes(&png_bytes(4)).unwrap();
    assert!(!other.shares_data_with(&a));
    assert!(c.get_from_bytes(b"junk").is_err());
    assert_eq!(c.len(), 2);
}

#[test]
fn b4_path_loads_are_cached_by_path() {
    let (_, c) = cache();
    let dir = std::env::temp_dir().join(format!("syrp-image-b4-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.png");
    std::fs::write(&path, png_bytes(2)).unwrap();
    let a = c.get_from_path(&path).unwrap();
    assert!(a.shares_data_with(&c.get_from_path(&path).unwrap()));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn b4_hash_codes_add_and_get() {
    let (_, c) = cache();
    let img = Image::new(PixelFormat::Rgb, 2, 2, true).unwrap();
    c.add_image_to_cache(img.clone(), 42);
    assert!(c.get_from_hash_code(42).unwrap().shares_data_with(&img));
    assert!(c.get_from_hash_code(43).is_none());
    c.add_image_to_cache(Image::new(PixelFormat::Rgb, 3, 3, true).unwrap(), 42);
    assert_eq!(c.get_from_hash_code(42).unwrap().width(), 3);
}

#[test]
fn b4_unused_images_are_released_after_the_timeout() {
    let (clock, c) = cache();
    c.add_image_to_cache(Image::new(PixelFormat::Rgb, 2, 2, true).unwrap(), 1);
    clock.advance(4999);
    c.release_unused_images();
    assert_eq!(c.len(), 1, "still inside the default 5000 ms");
    clock.advance(1);
    c.release_unused_images();
    assert!(c.is_empty());
}

#[test]
fn b4_use_resets_the_idle_time_and_set_cache_timeout_changes_it() {
    let (clock, c) = cache();
    c.set_cache_timeout(100);
    c.add_image_to_cache(Image::new(PixelFormat::Rgb, 2, 2, true).unwrap(), 1);
    clock.advance(90);
    assert!(c.get_from_hash_code(1).is_some());
    clock.advance(90);
    assert!(c.get_from_hash_code(1).is_some(), "used 90 ms ago");
    clock.advance(100);
    assert!(c.get_from_hash_code(1).is_none());
}

#[test]
fn b4_images_someone_holds_are_kept_past_the_timeout() {
    let (clock, c) = cache();
    let held = Image::new(PixelFormat::Rgb, 2, 2, true).unwrap();
    c.add_image_to_cache(held.clone(), 1);
    clock.advance(60_000);
    c.release_unused_images();
    assert_eq!(c.len(), 1);
    drop(held);
    c.release_unused_images();
    assert!(c.is_empty(), "idle for 60 s and nobody holds it now");
}

#[test]
fn b4_cache_works_from_many_threads() {
    let c = Arc::new(ImageCache::new());
    let bytes = Arc::new(png_bytes(8));
    let hs: Vec<_> = (0..4)
        .map(|_| {
            let (c, b) = (c.clone(), bytes.clone());
            std::thread::spawn(move || {
                (0..20).for_each(|_| assert_eq!(c.get_from_bytes(&b).unwrap().width(), 8))
            })
        })
        .collect();
    hs.into_iter().for_each(|h| h.join().unwrap());
}

// ---- kernel ----

fn dot(w: u32) -> Image {
    let mut i = Image::new(PixelFormat::Argb, w, w, true).unwrap();
    i.set_pixel_at(w as i32 / 2, w as i32 / 2, Colour::WHITE);
    i
}

#[test]
fn b4_kernel_values_sum_and_rescale() {
    let mut k = ImageConvolutionKernel::new(3).unwrap();
    assert!(ImageConvolutionKernel::new(0).is_err() && ImageConvolutionKernel::new(5000).is_err());
    k.set_kernel_value(0, 0, 1.0);
    k.set_kernel_value(2, 2, 3.0);
    k.set_kernel_value(9, 9, 5.0);
    assert_eq!(k.sum(), 4.0);
    k.set_overall_sum(1.0);
    assert!((k.sum() - 1.0).abs() < 1e-6);
    k.rescale_all_values(2.0);
    assert!((k.sum() - 2.0).abs() < 1e-6);
    k.clear();
    assert_eq!(k.sum(), 0.0);
    k.set_overall_sum(1.0);
    assert_eq!(k.sum(), 0.0, "a zero kernel cannot be rescaled");
}

#[test]
fn b4_identity_kernel_copies_the_area_only() {
    let src = dot(5);
    let mut dest = Image::new(PixelFormat::Argb, 5, 5, true).unwrap();
    let mut k = ImageConvolutionKernel::new(1).unwrap();
    k.set_kernel_value(0, 0, 1.0);
    k.apply_to_image(&mut dest, &src, Rect::new(0, 0, 5, 2));
    assert_eq!(dest.pixel_at(2, 2), Colour::TRANSPARENT, "outside the area");
    k.apply_to_image(&mut dest, &src, Rect::new(0, 0, 5, 5));
    assert_eq!(dest.pixel_at(2, 2), Colour::WHITE);
}

#[test]
fn b4_gaussian_is_normalised_symmetric_and_peaked() {
    let mut k = ImageConvolutionKernel::new(9).unwrap();
    k.create_gaussian_blur(3.0);
    assert!((k.sum() - 1.0).abs() < 1e-5);
    assert_eq!(k.kernel_value(3, 4), k.kernel_value(5, 4));
    assert_eq!(k.kernel_value(4, 3), k.kernel_value(4, 5));
    assert!(k.kernel_value(4, 4) > k.kernel_value(3, 4));
    k.create_gaussian_blur(0.0);
    assert_eq!(k.kernel_value(4, 4), 1.0);
}

#[test]
fn b4_separable_blur_matches_the_two_dimensional_kernel() {
    let src = dot(15);
    let mut sep = ImageConvolutionKernel::new(7).unwrap();
    sep.create_gaussian_blur(2.0);
    let mut full = sep.clone();
    // Setting any value to itself drops the separable fast path but keeps the numbers.
    let v = full.kernel_value(0, 0);
    full.set_kernel_value(0, 0, v);
    let (mut a, mut b) = (src.clone(), src.clone());
    sep.apply_to_image(&mut a, &src, src.bounds());
    full.apply_to_image(&mut b, &src, src.bounds());
    for y in 0..15 {
        for x in 0..15 {
            let (p, q) = (a.pixel_at(x, y).to_rgba()[3], b.pixel_at(x, y).to_rgba()[3]);
            assert!(p.abs_diff(q) <= 1, "{x},{y}: {p} vs {q}");
        }
    }
}

#[test]
fn b4_edges_count_as_transparent_syrp_choice() {
    let mut src = Image::new(PixelFormat::Argb, 4, 4, true).unwrap();
    src.clear(src.bounds(), Colour::WHITE);
    let mut dest = src.clone();
    let mut k = ImageConvolutionKernel::new(3).unwrap();
    k.create_gaussian_blur(2.0);
    k.apply_to_image(&mut dest, &src, src.bounds());
    assert_eq!(dest.pixel_at(2, 2), Colour::WHITE);
    assert!(dest.pixel_at(0, 0).to_rgba()[3] < 200, "the corner fades");
}

#[test]
fn b4_mismatched_formats_and_empty_areas_change_nothing() {
    let src = dot(5);
    let mut dest = Image::new(PixelFormat::Rgb, 5, 5, true).unwrap();
    let mut k = ImageConvolutionKernel::new(1).unwrap();
    k.set_kernel_value(0, 0, 1.0);
    k.apply_to_image(&mut dest, &src, src.bounds());
    assert_eq!(dest.pixel_at(2, 2), Colour::BLACK);
    let mut same = Image::new(PixelFormat::Argb, 5, 5, true).unwrap();
    k.apply_to_image(&mut same, &src, Rect::new(9, 9, 3, 3));
    k.apply_to_image(&mut same, &Image::null(), src.bounds());
    assert_eq!(same.pixel_at(2, 2), Colour::TRANSPARENT);
}
