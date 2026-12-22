// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WebP, wrapped around `image-webp`. Decode only.

use std::io::Read;

use crate::codec::{argb_from_rgba, check_size, decode_error, read_limited, rgb_from_rgb};
use crate::{Image, ImageError, ImageFormat};

/// WebP: decodes lossy and lossless still images; animated files are refused with
/// [`ImageError::Unsupported`]. There is no encoder, as JUCE does not write WebP.
///
/// ```
/// use syrp_image::{ImageFormat, WebpFormat};
/// assert!(WebpFormat.can_understand(b"RIFF\0\0\0\0WEBPVP8 "));
/// ```
#[doc(alias = "WebPImageFormat")]
#[derive(Clone, Copy, Debug, Default)]
pub struct WebpFormat;

impl ImageFormat for WebpFormat {
    fn name(&self) -> &'static str {
        "WebP"
    }

    fn can_understand(&self, header: &[u8]) -> bool {
        header.len() >= 12 && &header[..4] == b"RIFF" && &header[8..12] == b"WEBP"
    }

    fn decode(&self, input: &mut dyn Read) -> Result<Image, ImageError> {
        let bytes = read_limited(input)?;
        let mut dec = image_webp::WebPDecoder::new(std::io::Cursor::new(&bytes))
            .map_err(|e| decode_error("WebP", e))?;
        let (w, h) = dec.dimensions();
        let (w, h) = check_size("WebP", u64::from(w), u64::from(h))?;
        if dec.is_animated() {
            return Err(ImageError::Unsupported {
                format: "WebP",
                what: "decode animations",
            });
        }
        dec.set_memory_limit(1 << 30);
        let len = dec.output_buffer_size().ok_or(ImageError::TooLarge {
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
        dec.read_image(&mut buf)
            .map_err(|e| decode_error("WebP", e))?;
        if dec.has_alpha() {
            argb_from_rgba(w, h, &buf)
        } else {
            rgb_from_rgb(w, h, &buf)
        }
    }
}
