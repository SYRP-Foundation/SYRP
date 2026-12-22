// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! GIF, wrapped around the `gif` crate. Decode only.

use std::io::Read;

use crate::codec::{argb_from_rgba, check_size, decode_error, read_limited};
use crate::{Image, ImageError, ImageFormat};

/// GIF: decodes the first frame only, as JUCE documents; there is no encoder.
///
/// The image is the file's logical screen, with the frame drawn at its offset and everything
/// else transparent. Transparent palette entries become transparent pixels.
///
/// ```
/// use syrp_image::{Image, ImageFormat, GifFormat, PixelFormat};
/// let img = Image::new(PixelFormat::Argb, 1, 1, true).unwrap();
/// assert!(GifFormat.encode(&img, &mut Vec::new()).is_err());
/// ```
#[doc(alias = "GIFImageFormat")]
#[derive(Clone, Copy, Debug, Default)]
pub struct GifFormat;

impl ImageFormat for GifFormat {
    fn name(&self) -> &'static str {
        "GIF"
    }

    fn can_understand(&self, header: &[u8]) -> bool {
        header.starts_with(b"GIF87a") || header.starts_with(b"GIF89a")
    }

    fn decode(&self, input: &mut dyn Read) -> Result<Image, ImageError> {
        let bytes = read_limited(input)?;
        let mut opts = gif::DecodeOptions::new();
        opts.set_color_output(gif::ColorOutput::RGBA);
        opts.set_memory_limit(gif::MemoryLimit::Bytes(
            std::num::NonZeroU64::new(1 << 30).unwrap_or(std::num::NonZeroU64::MIN),
        ));
        let mut dec = opts
            .read_info(&bytes[..])
            .map_err(|e| decode_error("GIF", e))?;
        let (w, h) = check_size("GIF", u64::from(dec.width()), u64::from(dec.height()))?;
        let frame = dec
            .read_next_frame()
            .map_err(|e| decode_error("GIF", e))?
            .ok_or_else(|| decode_error("GIF", "the file has no frames"))?;
        let (fx, fy, fw, fh) = (
            u32::from(frame.left),
            u32::from(frame.top),
            u32::from(frame.width),
            u32::from(frame.height),
        );
        if fx + fw > w || fy + fh > h || frame.buffer.len() != fw as usize * fh as usize * 4 {
            return Err(decode_error(
                "GIF",
                "the frame does not fit the logical screen",
            ));
        }
        let canvas_row = w as usize * 4;
        let mut rgba = vec![0u8; 0];
        rgba.try_reserve_exact(canvas_row * h as usize)
            .map_err(|_| ImageError::TooLarge {
                width: w,
                height: h,
            })?;
        rgba.resize(canvas_row * h as usize, 0);
        for y in 0..fh as usize {
            let to = (fy as usize + y) * canvas_row + fx as usize * 4;
            rgba[to..to + fw as usize * 4]
                .copy_from_slice(&frame.buffer[y * fw as usize * 4..][..fw as usize * 4]);
        }
        argb_from_rgba(w, h, &rgba)
    }
}
