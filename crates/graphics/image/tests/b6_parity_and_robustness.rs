// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B6: round trips, decoder robustness and the parity scenario files.

use std::path::PathBuf;

use proptest::prelude::*;
use syrp_gfx_api::Colour;
use syrp_image::{
    GifFormat, Image, ImageFormat, JpegFormat, PixelFormat, PngFormat, WebpFormat, load_from_bytes,
};

fn pattern(format: PixelFormat, w: u32, h: u32) -> Image {
    let mut i = Image::new(format, w, h, true).unwrap();
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let a = if format == PixelFormat::Rgb {
                255
            } else {
                40 + ((x * 31 + y * 17) % 200) as u8
            };
            i.set_pixel_at(
                x,
                y,
                Colour::from_rgba((x * 40) as u8, (y * 50) as u8, (x * y * 9) as u8, a),
            );
        }
    }
    i
}

fn same(a: &Image, b: &Image, tol: u8) -> bool {
    a.width() == b.width()
        && a.height() == b.height()
        && (0..a.height() as i32).all(|y| {
            (0..a.width() as i32).all(|x| {
                a.pixel_at(x, y)
                    .to_rgba()
                    .iter()
                    .zip(b.pixel_at(x, y).to_rgba())
                    .all(|(p, q)| p.abs_diff(q) <= tol)
            })
        })
}

fn encoders() -> Vec<(&'static str, Box<dyn ImageFormat>, PixelFormat, u8)> {
    vec![
        ("png argb", Box::new(PngFormat), PixelFormat::Argb, 0),
        ("png rgb", Box::new(PngFormat), PixelFormat::Rgb, 0),
        (
            "jpeg rgb",
            Box::new(JpegFormat::new().with_quality(1.0)),
            PixelFormat::Rgb,
            40,
        ),
    ]
}

#[test]
fn b6_every_encoder_round_trips_at_several_sizes_and_formats() {
    for (name, enc, fmt, tol) in encoders() {
        for (w, h) in [(1, 1), (2, 7), (16, 16), (33, 5), (64, 48)] {
            let img = pattern(fmt, w, h);
            let mut bytes = Vec::new();
            enc.encode(&img, &mut bytes).unwrap();
            let back = load_from_bytes(&bytes).unwrap();
            // A smooth JPEG pattern would be cleaner, but the tolerance covers 4:2:0 chroma loss.
            assert!(same(&img, &back, tol), "{name} {w}x{h}");
        }
    }
}

fn samples() -> Vec<Vec<u8>> {
    let img = pattern(PixelFormat::Argb, 12, 9);
    let (mut p, mut j) = (Vec::new(), Vec::new());
    PngFormat.encode(&img, &mut p).unwrap();
    JpegFormat::new().encode(&img, &mut j).unwrap();
    let mut w = Vec::new();
    let rgba: Vec<u8> = (0..9)
        .flat_map(|y| (0..12).flat_map(move |x| [x as u8 * 20, y as u8 * 20, 7, 255]))
        .collect();
    image_webp::WebPEncoder::new(&mut w)
        .encode(&rgba, 12, 9, image_webp::ColorType::Rgba8)
        .unwrap();
    vec![p, j, w, gif_bytes()]
}

#[test]
fn b6_decoders_stay_inside_the_input_size_syrp_choice() {
    // A decoder must not allocate more than its input justifies: a tiny file that claims a
    // huge image is refused before pixels are allocated.
    let mut png = samples().remove(0);
    png[16..20].copy_from_slice(&60_000u32.to_be_bytes());
    png[20..24].copy_from_slice(&60_000u32.to_be_bytes());
    assert!(PngFormat.decode(&mut &png[..]).is_err());
    let mut gif = gif_bytes();
    gif[6..8].copy_from_slice(&65_535u16.to_le_bytes());
    gif[8..10].copy_from_slice(&65_535u16.to_le_bytes());
    assert!(GifFormat.decode(&mut &gif[..]).is_err());
    let mut webp = samples().remove(2);
    assert!(WebpFormat.decode(&mut &webp[..]).is_ok());
    webp.truncate(20);
    assert!(WebpFormat.decode(&mut &webp[..]).is_err());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn b6_flipped_bytes_never_panic(which in 0usize..4, pos in any::<prop::sample::Index>(), val in any::<u8>()) {
        let mut bytes = samples().swap_remove(which);
        let i = pos.index(bytes.len());
        bytes[i] ^= val | 1;
        if let Ok(img) = load_from_bytes(&bytes) {
            // Whatever decodes is a valid image within Syrp's size limit.
            prop_assert!(img.width() > 0 && u64::from(img.width()) * u64::from(img.height()) <= 1 << 28);
        }
    }

    #[test]
    fn b6_truncated_input_never_panics(which in 0usize..4, cut in any::<prop::sample::Index>()) {
        let bytes = samples().swap_remove(which);
        let n = cut.index(bytes.len());
        let _ = load_from_bytes(&bytes[..n]);
    }

    #[test]
    fn b6_random_bytes_after_a_valid_signature_never_panic(
        which in 0usize..4, tail in prop::collection::vec(any::<u8>(), 0..200)
    ) {
        let sig: &[&[u8]] = &[b"\x89PNG\r\n\x1a\n", b"\xff\xd8\xff\xe0", b"GIF89a", b"RIFF\0\0\0\0WEBP"];
        let mut bytes = sig[which].to_vec();
        bytes.extend(tail);
        let _ = load_from_bytes(&bytes);
    }
}

// ---- scenario inputs ----

fn gif_bytes() -> Vec<u8> {
    // 2 x 2, palette red green blue white, LZW minimum code size 2 with 3-bit codes:
    // clear 0 1 clear 2 3 end.
    let codes = [4u32, 0, 1, 4, 2, 3, 5];
    let (mut bits, mut n, mut data) = (0u32, 0, Vec::new());
    for c in codes {
        bits |= c << n;
        n += 3;
        while n >= 8 {
            data.push(bits as u8);
            bits >>= 8;
            n -= 8;
        }
    }
    if n > 0 {
        data.push(bits as u8);
    }
    let mut g = b"GIF89a".to_vec();
    g.extend([
        2,
        0,
        2,
        0,
        0b1000_0001,
        0,
        0,
        255,
        0,
        0,
        0,
        255,
        0,
        0,
        0,
        255,
        255,
        255,
        255,
    ]);
    g.extend([0x2c, 0, 0, 0, 0, 2, 0, 2, 0, 0, 2, data.len() as u8]);
    g.extend(data);
    g.extend([0, 0x3b]);
    g
}

fn scenario_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../parity/scenarios/gfx/images")
}

fn expected_inputs() -> Vec<(&'static str, Vec<u8>, Image, u8)> {
    let rgba = pattern(PixelFormat::Argb, 5, 4);
    let rgb = pattern(PixelFormat::Rgb, 5, 4);
    let photo = pattern(PixelFormat::Rgb, 16, 16);
    let enc = |f: &dyn ImageFormat, i: &Image| {
        let mut v = Vec::new();
        f.encode(i, &mut v).unwrap();
        v
    };
    let mut webp = Vec::new();
    let flat: Vec<u8> = (0..4)
        .flat_map(|y| (0..6).flat_map(move |x| lossless_px(x, y)))
        .collect();
    image_webp::WebPEncoder::new(&mut webp)
        .encode(&flat, 6, 4, image_webp::ColorType::Rgba8)
        .unwrap();
    let gif = load_from_bytes(&gif_bytes()).unwrap();
    vec![
        ("rgba_5x4.png", enc(&PngFormat, &rgba), rgba, 0),
        ("rgb_5x4.png", enc(&PngFormat, &rgb), rgb, 0),
        (
            "photo_16x16.jpg",
            enc(&JpegFormat::new().with_quality(0.9), &photo),
            photo,
            40,
        ),
        ("four_colours_2x2.gif", gif_bytes(), gif, 0),
        (
            "lossless_6x4.webp",
            webp,
            load_from_bytes(&{
                let mut w = Vec::new();
                image_webp::WebPEncoder::new(&mut w)
                    .encode(&flat, 6, 4, image_webp::ColorType::Rgba8)
                    .unwrap();
                w
            })
            .unwrap(),
            0,
        ),
    ]
}

fn lossless_px(x: u32, y: u32) -> [u8; 4] {
    [
        (x * 40) as u8,
        (y * 60) as u8,
        ((x + y) * 20) as u8,
        255 - (x * 10) as u8,
    ]
}

/// Run with `SYRP_REGEN_PARITY=1` to rewrite the input files after an encoder changes.
#[test]
fn b6_scenario_input_files_decode_to_the_expected_pixels() {
    let dir = scenario_dir().join("inputs");
    for (name, bytes, expected, tol) in expected_inputs() {
        let path = dir.join(name);
        if std::env::var_os("SYRP_REGEN_PARITY").is_some() {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(&path, &bytes).unwrap();
        }
        let on_disk = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let img = load_from_bytes(&on_disk).unwrap();
        assert!(same(&img, &expected, tol), "{name}");
    }
}

#[test]
fn b6_scenario_files_are_well_formed_and_cover_the_ledger_rows() {
    let mut rows = Vec::new();
    for name in ["decode", "convolution", "effects"] {
        let text = std::fs::read_to_string(scenario_dir().join(format!("{name}.json"))).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["juce_tag"], "9.0.4");
        assert_eq!(v["wp"], "WP-3.1-03");
        assert!(v["id"].as_str().unwrap().starts_with("gfx/images/"));
        assert!(!v["steps"].as_array().unwrap().is_empty());
        rows.extend(
            v["ledger_rows"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r.as_str().unwrap().to_string()),
        );
        for step in v["steps"].as_array().unwrap() {
            if let Some(f) = step["file"].as_str() {
                assert!(scenario_dir().join(f).is_file(), "{f}");
            }
        }
    }
    for row in [
        "juce_graphics/ImageFileFormat",
        "juce_graphics/GIFImageFormat",
        "juce_graphics/WebPImageFormat",
        "juce_graphics/ImageConvolutionKernel",
        "juce_graphics/DropShadow",
        "juce_graphics/GlowEffect",
    ] {
        assert!(rows.iter().any(|r| r == row), "{row}");
    }
}
