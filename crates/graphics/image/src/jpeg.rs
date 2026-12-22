// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! JPEG, wrapped around `zune-jpeg` (decode) and `jpeg-encoder` (encode).

use std::io::{Read, Write};

use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

use crate::codec::{check_size, decode_error, read_limited, rgb_from_rgb};
use crate::{Image, ImageError, ImageFormat, PixelFormat};

/// JPEG: decodes baseline and progressive files to [`PixelFormat::Rgb`], encodes at a quality.
///
/// The EXIF orientation tag is not applied and embedded colour profiles are ignored: pixels come
/// back as stored (Syrp's choice). Images with alpha are written composited over black;
/// single-channel images are written as grey from their alpha.
///
/// ```
/// use syrp_image::{Image, ImageFormat, JpegFormat, PixelFormat};
/// let img = Image::new(PixelFormat::Rgb, 16, 8, true).unwrap();
/// let mut bytes = Vec::new();
/// JpegFormat::new().with_quality(0.9).encode(&img, &mut bytes).unwrap();
/// let back = JpegFormat::new().decode(&mut &bytes[..]).unwrap();
/// assert_eq!((back.width(), back.height()), (16, 8));
/// ```
#[doc(alias = "JPEGImageFormat")]
#[derive(Clone, Copy, Debug)]
pub struct JpegFormat {
    quality: f32,
}

impl JpegFormat {
    /// The default quality, 0.85 (JUCE's documentation names none; Syrp's choice).
    pub const DEFAULT_QUALITY: f32 = 0.85;
    pub(crate) const DEFAULT: JpegFormat = JpegFormat {
        quality: Self::DEFAULT_QUALITY,
    };

    /// A format that writes at the default quality.
    ///
    /// ```
    /// assert_eq!(syrp_image::JpegFormat::new().quality(), 0.85);
    /// ```
    pub const fn new() -> Self {
        Self::DEFAULT
    }

    /// Sets the quality, 0.0 (smallest) to 1.0 (best). Out-of-range values are clamped and a
    /// negative or NaN value means the default.
    ///
    /// ```
    /// assert_eq!(syrp_image::JpegFormat::new().with_quality(2.0).quality(), 1.0);
    /// assert_eq!(syrp_image::JpegFormat::new().with_quality(-1.0).quality(), 0.85);
    /// ```
    #[must_use]
    pub fn with_quality(mut self, quality: f32) -> Self {
        self.quality = if quality.is_nan() || quality < 0.0 {
            Self::DEFAULT_QUALITY
        } else {
            quality.min(1.0)
        };
        self
    }

    /// The quality that `encode` uses.
    ///
    /// ```
    /// assert_eq!(syrp_image::JpegFormat::default().quality(), 0.85);
    /// ```
    pub const fn quality(&self) -> f32 {
        self.quality
    }
}

impl Default for JpegFormat {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl ImageFormat for JpegFormat {
    fn name(&self) -> &'static str {
        "JPEG"
    }

    fn can_understand(&self, header: &[u8]) -> bool {
        header.starts_with(&[0xff, 0xd8, 0xff])
    }

    fn decode(&self, input: &mut dyn Read) -> Result<Image, ImageError> {
        let bytes = read_limited(input)?;
        let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
        let mut dec = JpegDecoder::new_with_options(ZCursor::new(&bytes[..]), options);
        dec.decode_headers().map_err(|e| decode_error("JPEG", e))?;
        let info = dec
            .info()
            .ok_or_else(|| decode_error("JPEG", "no frame header"))?;
        let (w, h) = check_size("JPEG", u64::from(info.width), u64::from(info.height))?;
        let pixels = dec.decode().map_err(|e| decode_error("JPEG", e))?;
        if pixels.len() != w as usize * h as usize * 3 {
            return Err(decode_error(
                "JPEG",
                "the decoder returned an unexpected size",
            ));
        }
        rgb_from_rgb(w, h, &pixels)
    }

    fn encode(&self, image: &Image, output: &mut dyn Write) -> Result<(), ImageError> {
        let d = image.data.as_ref().ok_or(ImageError::NullImage)?;
        let too_big = ImageError::Unsupported {
            format: "JPEG",
            what: "hold more than 65535 pixels on a side",
        };
        let (w, h) = (
            u16::try_from(d.width).map_err(|_| too_big.clone())?,
            u16::try_from(d.height).map_err(|_| too_big)?,
        );
        let quality = (self.quality * 100.0).round().clamp(1.0, 100.0) as u8;
        let enc = jpeg_encoder::Encoder::new(output, quality);
        let io = |e: jpeg_encoder::EncodingError| ImageError::Io {
            reason: e.to_string(),
        };
        match d.format {
            PixelFormat::Rgb => enc
                .encode(&d.bytes, w, h, jpeg_encoder::ColorType::Rgb)
                .map_err(io),
            PixelFormat::SingleChannel => enc
                .encode(&d.bytes, w, h, jpeg_encoder::ColorType::Luma)
                .map_err(io),
            PixelFormat::Argb => {
                // Premultiplied colour over black is the colour without its alpha.
                let rgb = image.converted_to_format(PixelFormat::Rgb);
                let r = rgb.data.as_ref().ok_or(ImageError::NullImage)?;
                enc.encode(&r.bytes, w, h, jpeg_encoder::ColorType::Rgb)
                    .map_err(io)
            }
        }
    }
}
