// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3: the image store, `DrawImage` and `PushClipMask`.

mod common;

use common::{BLUE, RED, area, near, px};
use syrp_error::Diagnostic;
use syrp_geom::{AffineTransform, Rect, RectanglePlacement};
use syrp_gfx_api::{Colour, DisplayList, ImageHandle, RenderError, RenderTarget, Renderer};
use syrp_gfx_api::{ResamplingQuality, ResamplingQuality::Low};
use syrp_render_cpu::{CpuRenderer, ImageStore};

const IMAGE: ImageHandle = ImageHandle::from_raw(7);
const STRETCH: RectanglePlacement = RectanglePlacement::STRETCH_TO_FIT;
const R: [u8; 4] = [255, 0, 0, 255];
const G: [u8; 4] = [0, 255, 0, 255];
const CLEAR: [u8; 4] = [0; 4];

/// Renders a list with `pixels` as the image.
fn with_image(
    size: (u32, u32),
    pixels: &[[u8; 4]],
    target: (u32, u32),
    f: impl FnOnce(&mut DisplayList),
) -> RenderTarget {
    let mut renderer = CpuRenderer::new();
    let store = renderer.images_mut();
    store
        .insert(IMAGE, size.0, size.1, pixels.as_flattened())
        .unwrap();
    let mut list = DisplayList::new();
    f(&mut list);
    let mut target = RenderTarget::with_pixels(target.0, target.1, 1.0).unwrap();
    renderer.render(&list, &mut target).unwrap();
    target
}

#[test]
fn b3_the_store_inserts_replaces_and_removes() {
    let mut store = ImageStore::new();
    assert!(!store.contains(IMAGE));
    store.insert(IMAGE, 1, 1, &R).unwrap();
    store.insert(IMAGE, 2, 1, &[0; 8]).unwrap();
    assert!(store.contains(IMAGE));
    assert!(store.remove(IMAGE) && !store.remove(IMAGE) && !store.contains(IMAGE));
}

#[test]
fn b3_bad_images_are_refused_with_a_code_and_change_nothing() {
    let mut store = ImageStore::new();
    let mut code = |w, h, pixels: &[u8]| {
        let error = store.insert(IMAGE, w, h, pixels).unwrap_err();
        assert!(!store.contains(IMAGE));
        error.code().as_str().to_owned()
    };
    assert_eq!(code(2, 1, &R), "SYRP-GFX-0201");
    assert_eq!(code(1, 1, &[0; 5]), "SYRP-GFX-0201");
    assert_eq!(code(65_536, 0, &[]), "SYRP-GFX-0202");
    assert_eq!(code(u32::MAX, u32::MAX, &[]), "SYRP-GFX-0202");
    assert_eq!(code(1, 1, &[0, 0, 9, 8]), "SYRP-GFX-0203");
}

#[test]
fn b3_missing_images_fail_the_render() {
    let missing = ImageHandle::from_raw(8);
    let mut target = RenderTarget::with_pixels(2, 2, 1.0).unwrap();
    for mask in [false, true] {
        let mut list = DisplayList::new();
        if mask {
            list.push_clip_mask(missing, AffineTransform::IDENTITY);
        } else {
            list.draw_image(missing, Rect::new(0, 0, 2, 2), STRETCH, Low);
        }
        let result = CpuRenderer::new().render(&list, &mut target);
        assert_eq!(result, Err(RenderError::UnknownImage(missing)));
    }
}

#[test]
fn b3_pixels_land_unchanged_at_their_own_size() {
    for quality in [Low, ResamplingQuality::Medium, ResamplingQuality::High] {
        let half = [0, 0, 128, 128];
        let t = with_image((2, 2), &[R, G, half, CLEAR], (4, 4), |l| {
            l.draw_image(IMAGE, Rect::new(1, 1, 2, 2), STRETCH, quality);
        });
        for (x, y, want) in [
            (1, 1, R),
            (2, 1, G),
            (1, 2, half),
            (2, 2, CLEAR),
            (0, 0, CLEAR),
        ] {
            near(&t, x, y, want, 1);
        }
        assert_eq!(px(&t, 3, 1), CLEAR, "{quality:?}");
    }
}

#[test]
fn b3_low_is_nearest_and_the_others_blend() {
    let scaled = |quality| {
        with_image((2, 1), &[R, G], (16, 4), |l| {
            l.draw_image(IMAGE, Rect::new(0, 0, 16, 4), STRETCH, quality);
        })
    };
    let low = scaled(Low);
    assert_eq!((px(&low, 7, 1), px(&low, 8, 1)), (R, G));
    for quality in [ResamplingQuality::Medium, ResamplingQuality::High] {
        let t = scaled(quality);
        let [r, g, ..] = px(&t, 7, 1);
        assert!(r > 100 && g > 80 && r < 180, "{quality:?}: {r} {g}");
    }
    assert_ne!(
        scaled(ResamplingQuality::Medium).pixels(),
        scaled(ResamplingQuality::High).pixels()
    );
}

#[test]
fn b3_placement_is_honoured() {
    let placed = |placement| {
        with_image((2, 1), &[R, G], (8, 8), |l| {
            l.draw_image(IMAGE, Rect::new(0, 0, 8, 8), placement, Low);
        })
    };
    // Centred: 8 x 4 in the middle.
    let t = placed(RectanglePlacement::CENTRED);
    assert_eq!((px(&t, 0, 1), px(&t, 0, 2)), (CLEAR, R));
    assert_eq!((px(&t, 7, 5), px(&t, 7, 6)), (G, CLEAR));
    let t = placed(RectanglePlacement::X_MID | RectanglePlacement::Y_TOP);
    assert_eq!((px(&t, 0, 0), px(&t, 0, 4)), (R, CLEAR));
    let t = placed(STRETCH);
    assert_eq!((px(&t, 0, 0), px(&t, 7, 7)), (R, G));
}

#[test]
fn b3_a_filling_image_is_cut_at_the_destination_syrp_choice() {
    let t = with_image((2, 1), &[R, G], (8, 8), |l| {
        let fill = RectanglePlacement::CENTRED | RectanglePlacement::FILL_DESTINATION;
        l.draw_image(IMAGE, Rect::new(2, 2, 4, 4), fill, Low);
    });
    assert!((area(&t) - 16.0).abs() < 0.1);
    assert_eq!((px(&t, 3, 3), px(&t, 4, 3)), (R, G));
}

#[test]
fn b3_images_follow_transforms_clips_and_layers() {
    let t = with_image((2, 1), &[R, G], (8, 8), |l| {
        l.push_transform(AffineTransform::new(0.0, -1.0, 8.0, 1.0, 0.0, 0.0));
        l.push_clip_rect(Rect::new(0, 0, 8, 4));
        l.push_layer(0.5, Default::default());
        l.draw_image(IMAGE, Rect::new(0, 0, 8, 8), STRETCH, Low);
    });
    // A quarter turn: the image's left half is on top, and the clip keeps the right half.
    near(&t, 6, 1, [128, 0, 0, 128], 1);
    near(&t, 6, 6, [0, 128, 0, 128], 1);
    assert_eq!(px(&t, 2, 1), CLEAR);
}

#[test]
fn b3_a_mask_multiplies_by_the_images_alpha_until_its_pop() {
    let half = [10, 20, 30, 128];
    let t = with_image((2, 1), &[half, CLEAR], (4, 2), |l| {
        l.push_clip_mask(IMAGE, AffineTransform::IDENTITY);
        l.fill_rect(Rect::new(0, 0, 4, 1), RED);
        l.pop();
        l.fill_rect(Rect::new(0, 1, 4, 1), BLUE);
    });
    near(&t, 0, 0, [128, 0, 0, 128], 1);
    assert_eq!((px(&t, 1, 0), px(&t, 3, 0)), (CLEAR, CLEAR));
    assert_eq!(px(&t, 3, 1), [0, 0, 255, 255]);
}

#[test]
fn b3_masks_nest_and_follow_transforms() {
    let half = [0, 0, 0, 128];
    let t = with_image((2, 2), &[half; 4], (8, 8), |l| {
        l.push_transform(AffineTransform::translation(2.0, 2.0));
        l.push_clip_mask(IMAGE, AffineTransform::scale(2.0, 2.0));
        l.push_clip_mask(IMAGE, AffineTransform::IDENTITY);
        l.fill_rect(Rect::new(-2, -2, 8, 8), RED);
        l.pop();
        l.fill_rect(Rect::new(2, 2, 6, 6), RED);
    });
    near(&t, 2, 2, [64, 0, 0, 64], 1);
    near(&t, 5, 5, [128, 0, 0, 128], 1);
    assert_eq!((px(&t, 1, 1), px(&t, 6, 6)), (CLEAR, CLEAR));
}

#[test]
fn b3_a_layer_is_masked_once_as_a_whole() {
    let half = [0, 0, 0, 128];
    let t = with_image((4, 4), &[half; 16], (4, 4), |l| {
        l.push_clip_mask(IMAGE, AffineTransform::IDENTITY);
        l.push_layer(1.0, Default::default());
        l.fill_rect(Rect::new(0, 0, 4, 4), BLUE);
        l.fill_rect(Rect::new(0, 0, 4, 4), RED);
        l.push_clip_mask(IMAGE, AffineTransform::translation(2.0, 0.0));
        l.fill_rect(Rect::new(0, 0, 4, 4), BLUE);
        l.pop();
        l.pop();
        l.fill_rect(Rect::new(0, 2, 4, 2), RED);
    });
    near(&t, 1, 1, [128, 0, 0, 128], 1);
    near(&t, 3, 1, [64, 0, 64, 128], 1);
    near(&t, 1, 3, [192, 0, 0, 192], 1);
}

#[test]
fn b3_a_flat_mask_hides_everything_and_an_empty_image_draws_nothing() {
    let t = with_image((1, 1), &[R], (4, 4), |l| {
        for scale in [0.0, f64::NAN] {
            l.push_clip_mask(IMAGE, AffineTransform::scale(scale, scale));
            l.fill_rect(Rect::new(0, 0, 4, 4), RED);
            l.pop();
        }
    });
    assert_eq!(area(&t), 0.0);
    let t = with_image((0, 3), &[], (4, 4), |l| {
        l.draw_image(IMAGE, Rect::new(0, 0, 4, 4), STRETCH, Low);
        l.push_clip_mask(IMAGE, AffineTransform::IDENTITY);
        l.fill_rect(Rect::new(0, 0, 4, 4), RED);
    });
    assert_eq!(area(&t), 0.0);
}

#[test]
fn b3_a_rendered_target_can_be_an_image() {
    let first = common::draw(3, 3, |l| {
        let shape = common::poly(&[(0.2, 0.1), (2.9, 1.3), (0.7, 2.8)], true);
        l.fill_path(&shape, Colour::from_argb(0x80ff_8040));
    });
    let mut store = ImageStore::new();
    store.insert(IMAGE, 3, 3, first.pixels().unwrap()).unwrap();
}

#[test]
fn b3_thousands_of_masks_stay_cheap_and_then_hide_everything_syrp_choice() {
    // Without a limit these would hold 6 GB. Closed masks count too: the backend keeps them.
    for nested in [true, false] {
        let start = std::time::Instant::now();
        let t = with_image((1, 1), &[R], (1920, 1080), |l| {
            for i in 0..3_000 {
                l.push_clip_mask(IMAGE, AffineTransform::scale(1920.0, 1.0));
                l.fill_rect(Rect::new(i, 0, 1, 1), RED);
                if !nested {
                    l.pop();
                }
            }
            l.pop_all();
            l.fill_rect(Rect::new(0, 1, 1, 1), BLUE);
        });
        assert!(start.elapsed().as_secs() < 20, "took {:?}", start.elapsed());
        assert_eq!((px(&t, 0, 0), px(&t, 257, 0)), (R, R));
        assert_eq!(px(&t, 258, 0), CLEAR);
        assert_eq!(px(&t, 0, 1), [0, 0, 255, 255], "drawing goes on outside");
    }
}

#[test]
fn b3_a_mask_that_reaches_over_the_edges_lines_up() {
    let half = [0, 0, 0, 128];
    let t = with_image((4, 1), &[half, R, half, CLEAR], (4, 4), |l| {
        l.push_clip_mask(IMAGE, AffineTransform::new(1.0, 0.0, 2.0, 0.0, 9.0, -3.0));
        l.fill_rect(Rect::new(0, 0, 4, 4), RED);
        l.pop();
        l.push_clip_mask(IMAGE, AffineTransform::translation(-1.0, 3.0));
        l.fill_rect(Rect::new(0, 0, 4, 4), BLUE);
        l.pop();
        l.push_clip_mask(IMAGE, AffineTransform::translation(0.0, 4.0));
        l.fill_rect(Rect::new(0, 0, 4, 4), BLUE);
    });
    near(&t, 2, 1, [128, 0, 0, 128], 1);
    assert_eq!((px(&t, 1, 1), px(&t, 3, 1)), (CLEAR, R));
    near(&t, 1, 3, [0, 0, 128, 128], 1);
    assert_eq!(px(&t, 2, 2), px(&t, 2, 1));
    assert_eq!(px(&t, 0, 3), [0, 0, 255, 255]);
}
