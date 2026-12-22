// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! PNG, wrapped around the `png` crate.

use std::io::{Read, Write};

use crate::codec::{argb_from_rgba, check_size, decode_error, read_limited, rgb_from_rgb, to_rgba};
use crate::{Image, ImageError, ImageFormat, PixelFormat};

/// PNG: decodes every colour type and bit depth, encodes all three pixel formats.
///
/// Grey and RGB files without transparency decode to [`PixelFormat::Rgb`]; files with an alpha
/// channel or a `tRNS` chunk decode to [`PixelFormat::Argb`]. 16-bit samples are reduced to 8.
/// Only the first frame of an animated PNG is read, and colour profiles and gamma are ignored
/// (Syrp's choice). Single-channel images are written as grey plus alpha with black grey, so
/// they read back as black with the same alpha (Syrp's choice).
///
/// ```
/// use syrp_image::{Image, ImageFormat, PixelFormat, PngFormat};
/// let img = Image::new(PixelFormat::Rgb, 3, 3, true).unwrap();
/// let mut bytes = Vec::new();
/// PngFormat.encode(&img, &mut bytes).unwrap();
/// let back = PngFormat.decode(&mut &bytes[..]).unwrap();
/// assert_eq!((back.width(), back.format()), (3, Some(PixelFormat::Rgb)));
/// ```
#[doc(alias = "PNGImageFormat")]
#[derive(Clone, Copy, Debug, Default)]
pub struct PngFormat;

impl ImageFormat for PngFormat {
    fn name(&self) -> &'static str {
        "PNG"
    }

    fn can_understand(&self, header: &[u8]) -> bool {
        header.starts_with(b"\x89PNG\r\n\x1a\n")
    }

    fn decode(&self, input: &mut dyn Read) -> Result<Image, ImageError> {
        let bytes = read_limited(input)?;
        let mut decoder = png::Decoder::new_with_limits(
            std::io::Cursor::new(&bytes),
            png::Limits { bytes: 1 << 30 },
        );
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        decoder.set_ignore_iccp_chunk(true);
        let mut reader = decoder.read_info().map_err(|e| decode_error("PNG", e))?;
        let (w, h) = {
            let i = reader.info();
            check_size("PNG", u64::from(i.width), u64::from(i.height))?
        };
        let len = reader.output_buffer_size().ok_or(ImageError::TooLarge {
            width: w,
            height: h,
        })?;
        let mut buf = Vec::new();
        buf.try_reserve_exact(len)
            .map_err(|_| ImageError::TooLarge {
                width: w,
                height: h,
            })?;
        buf.resize(len, 0);
        let info = reader
            .next_frame(&mut buf)
            .map_err(|e| decode_error("PNG", e))?;
        let px = &buf[..info.buffer_size()];
        use png::ColorType::*;
        match info.color_type {
            Rgb => rgb_from_rgb(w, h, px),
            Rgba => argb_from_rgba(w, h, px),
            Grayscale => {
                let rgb: Vec<u8> = px.iter().flat_map(|&g| [g, g, g]).collect();
                rgb_from_rgb(w, h, &rgb)
            }
            GrayscaleAlpha => {
                let rgba: Vec<u8> = px
                    .chunks_exact(2)
                    .flat_map(|p| [p[0], p[0], p[0], p[1]])
                    .collect();
                argb_from_rgba(w, h, &rgba)
            }
            Indexed => Err(decode_error("PNG", "a palette was not expanded")),
        }
    }

    fn encode(&self, image: &Image, output: &mut dyn Write) -> Result<(), ImageError> {
        let d = image.data.as_ref().ok_or(ImageError::NullImage)?;
        let mut enc = png::Encoder::new(output, d.width, d.height);
        enc.set_depth(png::BitDepth::Eight);
        let io = |e: png::EncodingError| ImageError::Io {
            reason: e.to_string(),
        };
        match d.format {
            PixelFormat::Rgb => {
                enc.set_color(png::ColorType::Rgb);
                enc.write_header()
                    .map_err(io)?
                    .write_image_data(&d.bytes)
                    .map_err(io)
            }
            PixelFormat::Argb => {
                enc.set_color(png::ColorType::Rgba);
                let (_, _, rgba) = to_rgba(image)?;
                enc.write_header()
                    .map_err(io)?
                    .write_image_data(&rgba)
                    .map_err(io)
            }
            PixelFormat::SingleChannel => {
                enc.set_color(png::ColorType::GrayscaleAlpha);
                let ga: Vec<u8> = d.bytes.iter().flat_map(|&a| [0, a]).collect();
                enc.write_header()
                    .map_err(io)?
                    .write_image_data(&ga)
                    .map_err(io)
            }
        }
    }
}
