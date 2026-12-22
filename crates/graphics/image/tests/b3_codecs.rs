// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3: PNG, JPEG, GIF and WebP, looked up by content.

use syrp_error::Diagnostic;
use syrp_gfx_api::Colour;
use syrp_image::{
    GifFormat, Image, ImageError, ImageFormat, JpegFormat, PixelFormat, PngFormat, WebpFormat,
    find_format_for, load_from_bytes, load_from_path, load_from_reader,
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

// ---- hand-written PNG (public PNG specification) ----

fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
    }
    !c
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    out.extend((body.len() as u32).to_be_bytes());
    let mut k = kind.to_vec();
    k.extend(body);
    out.extend(&k);
    out.extend(crc32(&k).to_be_bytes());
}

/// A PNG whose scanlines (each starting with filter byte 0) are given raw, in stored deflate.
fn png(
    w: u32,
    h: u32,
    depth: u8,
    color: u8,
    scanlines: &[u8],
    extra: &[(&[u8; 4], Vec<u8>)],
) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend(w.to_be_bytes());
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([depth, color, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    for (k, b) in extra {
        chunk(&mut out, k, b);
    }
    let mut z = vec![0x78, 0x01, 0x01];
    z.extend((scanlines.len() as u16).to_le_bytes());
    z.extend((!(scanlines.len() as u16)).to_le_bytes());
    z.extend(scanlines);
    let (mut a, mut b) = (1u32, 0u32);
    for &v in scanlines {
        a = (a + u32::from(v)) % 65521;
        b = (b + a) % 65521;
    }
    z.extend(((b << 16) | a).to_be_bytes());
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

#[test]
fn b3_png_decodes_every_colour_type_and_depth() {
    let p = PngFormat;
    // Grey 1-bit: 0b10100000 -> pixels 1,0,1 ; 3x1
    let g1 = p
        .decode(&mut &png(3, 1, 1, 0, &[0, 0b1010_0000], &[])[..])
        .unwrap();
    assert_eq!(g1.format(), Some(PixelFormat::Rgb));
    assert_eq!(g1.pixel_at(0, 0), Colour::WHITE);
    assert_eq!(g1.pixel_at(1, 0), Colour::BLACK);
    // Grey 8-bit
    let g8 = p
        .decode(&mut &png(2, 1, 8, 0, &[0, 10, 200], &[])[..])
        .unwrap();
    assert_eq!(g8.pixel_at(1, 0), Colour::from_rgba(200, 200, 200, 255));
    // Grey 16-bit: high byte kept (+/- 1)
    let g16 = p
        .decode(&mut &png(1, 1, 16, 0, &[0, 0x80, 0x00], &[])[..])
        .unwrap();
    assert!(g16.pixel_at(0, 0).to_rgba()[0].abs_diff(128) <= 1);
    // RGB 8 and 16
    let rgb = p
        .decode(&mut &png(1, 1, 8, 2, &[0, 1, 2, 3], &[])[..])
        .unwrap();
    assert_eq!(rgb.pixel_at(0, 0), Colour::from_rgba(1, 2, 3, 255));
    let rgb16 = p
        .decode(&mut &png(1, 1, 16, 2, &[0, 255, 255, 0, 0, 128, 0], &[])[..])
        .unwrap();
    assert_eq!(rgb16.pixel_at(0, 0).to_rgba()[0], 255);
    // Palette 2-bit with tRNS: indices 0,1,2,3 in one byte
    let plte = vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 9, 9, 9];
    let pal = p
        .decode(
            &mut &png(
                4,
                1,
                2,
                3,
                &[0, 0b0001_1011],
                &[(b"PLTE", plte.clone()), (b"tRNS", vec![0, 128])],
            )[..],
        )
        .unwrap();
    assert_eq!(pal.format(), Some(PixelFormat::Argb));
    assert_eq!(pal.pixel_at(0, 0), Colour::TRANSPARENT);
    assert_eq!(pal.pixel_at(1, 0).to_rgba()[3], 128);
    assert_eq!(pal.pixel_at(2, 0), Colour::from_rgba(0, 0, 255, 255));
    let pal_opaque = p
        .decode(&mut &png(4, 1, 2, 3, &[0, 0b0001_1011], &[(b"PLTE", plte)])[..])
        .unwrap();
    assert_eq!(pal_opaque.format(), Some(PixelFormat::Rgb));
    // Grey+alpha and RGBA
    let ga = p
        .decode(&mut &png(1, 1, 8, 4, &[0, 100, 255], &[])[..])
        .unwrap();
    assert_eq!(ga.pixel_at(0, 0), Colour::from_rgba(100, 100, 100, 255));
    let rgba = p
        .decode(&mut &png(1, 1, 8, 6, &[0, 255, 0, 0, 128], &[])[..])
        .unwrap();
    assert_eq!(rgba.pixel_at(0, 0).to_rgba()[3], 128);
}

#[test]
fn b3_png_round_trips_each_format() {
    for (f, w, h) in [
        (PixelFormat::Argb, 5, 4),
        (PixelFormat::Rgb, 1, 9),
        (PixelFormat::Argb, 33, 2),
    ] {
        let img = pattern(f, w, h);
        let mut bytes = Vec::new();
        PngFormat.encode(&img, &mut bytes).unwrap();
        assert!(PngFormat.can_understand(&bytes));
        let back = PngFormat.decode(&mut &bytes[..]).unwrap();
        assert_eq!(
            (back.width(), back.height(), back.format()),
            (w, h, Some(f))
        );
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                assert_eq!(back.pixel_at(x, y), img.pixel_at(x, y));
            }
        }
    }
}

#[test]
fn b3_png_single_channel_keeps_alpha() {
    let img = pattern(PixelFormat::SingleChannel, 4, 3);
    let mut bytes = Vec::new();
    PngFormat.encode(&img, &mut bytes).unwrap();
    let back = PngFormat
        .decode(&mut &bytes[..])
        .unwrap()
        .converted_to_format(PixelFormat::SingleChannel);
    for y in 0..3 {
        for x in 0..4 {
            assert_eq!(back.pixel_at(x, y), img.pixel_at(x, y));
        }
    }
}

#[test]
fn b3_png_sizes_are_checked_before_allocating() {
    // A header claiming 100000 x 100000 pixels with no data.
    let big = png(100_000, 100_000, 8, 6, &[0], &[]);
    let e = PngFormat.decode(&mut &big[..]).unwrap_err();
    assert!(matches!(e, ImageError::TooLarge { .. }), "{e}");
    let zero = png(0, 4, 8, 6, &[0], &[]);
    assert!(PngFormat.decode(&mut &zero[..]).is_err());
}

#[test]
fn b3_icc_profile_is_ignored_syrp_choice() {
    let mut iccp = b"x\0\0".to_vec();
    iccp.extend([0x78, 0x01, 0x03, 0, 0, 0, 0, 1]);
    let with = png(1, 1, 8, 2, &[0, 9, 8, 7], &[(b"iCCP", iccp)]);
    let img = PngFormat.decode(&mut &with[..]).unwrap();
    assert_eq!(img.pixel_at(0, 0), Colour::from_rgba(9, 8, 7, 255));
}

// ---- JPEG ----

fn jpeg_bytes(img: &Image, progressive: bool, exif: Option<Vec<u8>>) -> Vec<u8> {
    let rgb = img.converted_to_format(PixelFormat::Rgb);
    let mut out = Vec::new();
    let mut enc = jpeg_encoder::Encoder::new(&mut out, 90);
    enc.set_progressive(progressive);
    if let Some(e) = exif {
        enc.add_exif_metadata(&e).unwrap();
    }
    let bits = syrp_image::BitmapData::read(&rgb, rgb.bounds()).unwrap();
    let bytes: Vec<u8> = (0..rgb.height())
        .flat_map(|y| bits.line(y).to_vec())
        .collect();
    enc.encode(
        &bytes,
        rgb.width() as u16,
        rgb.height() as u16,
        jpeg_encoder::ColorType::Rgb,
    )
    .unwrap();
    out
}

fn close(a: Colour, b: Colour, tol: u8) -> bool {
    a.to_rgba()
        .iter()
        .zip(b.to_rgba())
        .all(|(x, y)| x.abs_diff(y) <= tol)
}

#[test]
fn b3_jpeg_round_trips_within_tolerance_at_several_sizes() {
    for (w, h) in [(8, 8), (17, 5), (40, 33)] {
        let mut img = Image::new(PixelFormat::Rgb, w, h, true).unwrap();
        img.clear(img.bounds(), Colour::from_rgba(200, 100, 50, 255));
        let mut bytes = Vec::new();
        JpegFormat::new()
            .with_quality(1.0)
            .encode(&img, &mut bytes)
            .unwrap();
        let back = JpegFormat::new().decode(&mut &bytes[..]).unwrap();
        assert_eq!(
            (back.width(), back.height(), back.format()),
            (w, h, Some(PixelFormat::Rgb))
        );
        assert!(close(back.pixel_at(0, 0), img.pixel_at(0, 0), 4));
    }
}

#[test]
fn b3_jpeg_decodes_progressive_files() {
    let img = pattern(PixelFormat::Rgb, 24, 24);
    let base = JpegFormat::new()
        .decode(&mut &jpeg_bytes(&img, false, None)[..])
        .unwrap();
    let prog = JpegFormat::new()
        .decode(&mut &jpeg_bytes(&img, true, None)[..])
        .unwrap();
    assert_eq!((prog.width(), prog.height()), (24, 24));
    assert!(close(base.pixel_at(5, 5), prog.pixel_at(5, 5), 3));
}

#[test]
fn b3_jpeg_quality_clamps_and_changes_size() {
    let img = pattern(PixelFormat::Rgb, 32, 32);
    let (mut lo, mut hi) = (Vec::new(), Vec::new());
    JpegFormat::new()
        .with_quality(0.0)
        .encode(&img, &mut lo)
        .unwrap();
    JpegFormat::new()
        .with_quality(1.0)
        .encode(&img, &mut hi)
        .unwrap();
    assert!(lo.len() < hi.len());
    assert_eq!(
        JpegFormat::new().with_quality(f32::NAN).quality(),
        JpegFormat::DEFAULT_QUALITY
    );
}

#[test]
fn b3_jpeg_encodes_argb_and_single_channel() {
    for f in [PixelFormat::Argb, PixelFormat::SingleChannel] {
        let mut bytes = Vec::new();
        JpegFormat::new()
            .encode(&pattern(f, 9, 9), &mut bytes)
            .unwrap();
        assert_eq!(
            JpegFormat::new().decode(&mut &bytes[..]).unwrap().width(),
            9
        );
    }
    let big = Image::new(PixelFormat::Rgb, 70_000, 1, true).unwrap();
    assert!(JpegFormat::new().encode(&big, &mut Vec::new()).is_err());
}

#[test]
fn b3_exif_orientation_is_not_applied_syrp_choice() {
    // TIFF header (little endian), one IFD entry: Orientation (0x0112) = 6 (rotate 90).
    let mut exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec();
    exif.extend([0; 4]);
    let img = pattern(PixelFormat::Rgb, 24, 8);
    let back = JpegFormat::new()
        .decode(&mut &jpeg_bytes(&img, false, Some(exif))[..])
        .unwrap();
    assert_eq!((back.width(), back.height()), (24, 8));
}

// ---- GIF (hand-written from the GIF89a specification) ----

/// Packs 3-bit LZW codes: clear, two literals, repeated, then end. Min code size 2.
fn lzw(indices: &[u8]) -> Vec<u8> {
    let mut codes = Vec::new();
    for pair in indices.chunks(2) {
        codes.push(4u8);
        codes.extend(pair);
    }
    codes.push(5);
    let (mut bits, mut n, mut out) = (0u32, 0, Vec::new());
    for c in codes {
        bits |= u32::from(c) << n;
        n += 3;
        while n >= 8 {
            out.push(bits as u8);
            bits >>= 8;
            n -= 8;
        }
    }
    if n > 0 {
        out.push(bits as u8);
    }
    out
}

fn gif(
    w: u16,
    h: u16,
    frame: (u16, u16, u16, u16),
    indices: &[u8],
    transparent: Option<u8>,
    frames: usize,
) -> Vec<u8> {
    let mut g = b"GIF89a".to_vec();
    g.extend(w.to_le_bytes());
    g.extend(h.to_le_bytes());
    g.extend([0b1000_0001, 0, 0]); // global table of 4 entries
    g.extend([255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]);
    for _ in 0..frames {
        if let Some(t) = transparent {
            g.extend([0x21, 0xf9, 4, 1, 0, 0, t, 0]);
        }
        g.push(0x2c);
        for v in [frame.0, frame.1, frame.2, frame.3] {
            g.extend(v.to_le_bytes());
        }
        g.extend([0, 2]);
        let data = lzw(indices);
        g.push(data.len() as u8);
        g.extend(data);
        g.push(0);
    }
    g.push(0x3b);
    g
}

#[test]
fn b3_gif_decodes_the_first_frame_only() {
    let one = gif(2, 2, (0, 0, 2, 2), &[0, 1, 2, 3], None, 1);
    let two = gif(2, 2, (0, 0, 2, 2), &[0, 1, 2, 3], None, 2);
    let a = GifFormat.decode(&mut &one[..]).unwrap();
    let b = load_from_bytes(&two).unwrap();
    assert_eq!(
        (a.width(), a.height(), a.format()),
        (2, 2, Some(PixelFormat::Argb))
    );
    assert_eq!(a.pixel_at(0, 0), Colour::from_rgba(255, 0, 0, 255));
    assert_eq!(a.pixel_at(1, 1), Colour::WHITE);
    for y in 0..2 {
        for x in 0..2 {
            assert_eq!(a.pixel_at(x, y), b.pixel_at(x, y));
        }
    }
}

#[test]
fn b3_gif_transparency_and_frame_offset() {
    let g = gif(3, 3, (1, 1, 2, 2), &[0, 1, 2, 3], Some(1), 1);
    let img = GifFormat.decode(&mut &g[..]).unwrap();
    assert_eq!(img.pixel_at(0, 0), Colour::TRANSPARENT, "outside the frame");
    assert_eq!(img.pixel_at(1, 1), Colour::from_rgba(255, 0, 0, 255));
    assert_eq!(img.pixel_at(2, 1), Colour::TRANSPARENT, "transparent index");
    assert_eq!(img.pixel_at(2, 2), Colour::WHITE);
}

#[test]
fn b3_gif_has_no_encoder_and_frame_outside_screen_fails() {
    let e = GifFormat
        .encode(&pattern(PixelFormat::Argb, 2, 2), &mut Vec::new())
        .unwrap_err();
    assert_eq!(e.code().as_str(), "SYRP-IMAGE-0102");
    let bad = gif(2, 2, (1, 1, 2, 2), &[0, 1, 2, 3], None, 1);
    assert!(GifFormat.decode(&mut &bad[..]).is_err());
}

// ---- WebP ----

fn webp_lossless(img: &Image) -> Vec<u8> {
    let (w, h) = (img.width(), img.height());
    let mut rgba = Vec::new();
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            rgba.extend(img.pixel_at(x, y).to_rgba());
        }
    }
    let mut out = Vec::new();
    image_webp::WebPEncoder::new(&mut out)
        .encode(&rgba, w, h, image_webp::ColorType::Rgba8)
        .unwrap();
    out
}

#[test]
fn b3_webp_decodes_lossless_at_several_sizes() {
    for (w, h) in [(1, 1), (7, 5), (32, 16)] {
        let img = pattern(PixelFormat::Argb, w, h);
        let back = WebpFormat.decode(&mut &webp_lossless(&img)[..]).unwrap();
        assert_eq!((back.width(), back.height()), (w, h));
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                assert!(close(back.pixel_at(x, y), img.pixel_at(x, y), 1));
            }
        }
    }
}

#[test]
fn b3_webp_has_no_encoder() {
    let e = WebpFormat
        .encode(&pattern(PixelFormat::Argb, 2, 2), &mut Vec::new())
        .unwrap_err();
    assert_eq!(e.code().as_str(), "SYRP-IMAGE-0102");
}

// ---- lookup and loading ----

#[test]
fn b3_formats_are_found_by_content() {
    let img = pattern(PixelFormat::Argb, 3, 3);
    let mut p = Vec::new();
    PngFormat.encode(&img, &mut p).unwrap();
    let mut j = Vec::new();
    JpegFormat::new().encode(&img, &mut j).unwrap();
    for (bytes, name) in [
        (p, "PNG"),
        (j, "JPEG"),
        (gif(2, 2, (0, 0, 2, 2), &[0, 1, 2, 3], None, 1), "GIF"),
        (webp_lossless(&img), "WebP"),
    ] {
        assert_eq!(find_format_for(&bytes[..12]).unwrap().name(), name);
        assert!(load_from_bytes(&bytes).is_ok(), "{name}");
        assert!(load_from_reader(&mut &bytes[..]).is_ok(), "{name}");
    }
    assert!(find_format_for(b"").is_none());
    assert_eq!(
        load_from_bytes(b"hello world, not an image")
            .unwrap_err()
            .code()
            .as_str(),
        "SYRP-IMAGE-0101"
    );
}

#[test]
fn b3_load_from_path_ignores_the_extension() {
    let img = pattern(PixelFormat::Rgb, 4, 4);
    let mut bytes = Vec::new();
    PngFormat.encode(&img, &mut bytes).unwrap();
    let dir = std::env::temp_dir().join(format!("syrp-image-b3-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("looks-like.jpg");
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(load_from_path(&path).unwrap().width(), 4);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(
        load_from_path(dir.join("gone.png"))
            .unwrap_err()
            .code()
            .as_str(),
        "SYRP-IMAGE-0103"
    );
}

#[test]
fn b3_truncated_and_empty_input_gives_coded_errors() {
    let img = pattern(PixelFormat::Argb, 8, 8);
    let mut p = Vec::new();
    PngFormat.encode(&img, &mut p).unwrap();
    let mut j = Vec::new();
    JpegFormat::new().encode(&img, &mut j).unwrap();
    for bytes in [
        p,
        j,
        webp_lossless(&img),
        gif(2, 2, (0, 0, 2, 2), &[0, 1, 2, 3], None, 1),
    ] {
        for cut in [0, 1, 5, 12, bytes.len() / 2, bytes.len() - 1] {
            // Never panics; either an error or (for a lenient decoder) an image.
            let _ = load_from_bytes(&bytes[..cut]);
        }
        assert!(load_from_bytes(&bytes[..bytes.len() / 2]).is_err());
    }
}
