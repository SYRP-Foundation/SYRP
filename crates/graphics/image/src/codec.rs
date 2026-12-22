// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The [`ImageFormat`] trait and format lookup and loading by content.

use std::io::{Read, Write};
use std::path::Path;

use crate::{GifFormat, Image, ImageError, JpegFormat, PngFormat, WebpFormat};

/// Most input bytes read for one image (Syrp's choice).
pub(crate) const MAX_INPUT: u64 = 1 << 30;

/// A file format that images can be read from and, for some, written to.
///
/// ```
/// use syrp_image::{ImageFormat, PngFormat};
/// assert_eq!(PngFormat.name(), "PNG");
/// assert!(PngFormat.can_understand(b"\x89PNG\r\n\x1a\n...."));
/// ```
#[doc(alias = "ImageFileFormat")]
pub trait ImageFormat: Send + Sync {
    /// The format's name, for example `"PNG"`.
    fn name(&self) -> &'static str;
    /// Whether the first bytes of a file (at least 12 of them, when there are that many) look
    /// like this format.
    fn can_understand(&self, header: &[u8]) -> bool;
    /// Reads a whole image. Sizes are checked before pixels are allocated.
    fn decode(&self, input: &mut dyn Read) -> Result<Image, ImageError>;
    /// Writes an image. The default is [`ImageError::Unsupported`], for formats Syrp reads only.
    fn encode(&self, image: &Image, output: &mut dyn Write) -> Result<(), ImageError> {
        let _ = (image, output);
        Err(ImageError::Unsupported {
            format: self.name(),
            what: "be written",
        })
    }
}

static FORMATS: [&dyn ImageFormat; 4] = [&PngFormat, &JpegFormat::DEFAULT, &GifFormat, &WebpFormat];

/// The format that recognises `header` (the first bytes of the data), by content only.
///
/// ```
/// use syrp_image::find_format_for;
/// assert_eq!(find_format_for(b"GIF89a\x01\x00").unwrap().name(), "GIF");
/// assert!(find_format_for(b"hello").is_none());
/// ```
#[doc(alias = "findImageFormatForStream")]
pub fn find_format_for(header: &[u8]) -> Option<&'static dyn ImageFormat> {
    FORMATS.iter().copied().find(|f| f.can_understand(header))
}

pub(crate) fn read_limited(input: &mut dyn Read) -> Result<Vec<u8>, ImageError> {
    let mut bytes = Vec::new();
    input
        .take(MAX_INPUT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| ImageError::Io {
            reason: e.to_string(),
        })?;
    if bytes.len() as u64 > MAX_INPUT {
        return Err(ImageError::Io {
            reason: "the input is over 1 GiB".into(),
        });
    }
    Ok(bytes)
}

/// Decodes an image from memory, choosing the format by content.
///
/// ```
/// use syrp_image::{load_from_bytes, Image, PixelFormat, PngFormat, ImageFormat};
/// let img = Image::new(PixelFormat::Argb, 2, 2, true).unwrap();
/// let mut png = Vec::new();
/// PngFormat.encode(&img, &mut png).unwrap();
/// assert_eq!(load_from_bytes(&png).unwrap().width(), 2);
/// assert!(load_from_bytes(b"nope").is_err());
/// ```
pub fn load_from_bytes(bytes: &[u8]) -> Result<Image, ImageError> {
    let format = find_format_for(&bytes[..bytes.len().min(16)]).ok_or(ImageError::UnknownFormat)?;
    format.decode(&mut &bytes[..])
}

/// Decodes an image from a reader, choosing the format by content.
///
/// ```
/// use syrp_image::load_from_reader;
/// assert!(load_from_reader(&mut &b"GIF89a"[..]).is_err());
/// ```
pub fn load_from_reader(input: &mut dyn Read) -> Result<Image, ImageError> {
    load_from_bytes(&read_limited(input)?)
}

/// Decodes an image from a file; the extension is ignored.
///
/// ```
/// let err = syrp_image::load_from_path("/no/such/file.png").unwrap_err();
/// assert!(matches!(err, syrp_image::ImageError::Io { .. }));
/// ```
pub fn load_from_path(path: impl AsRef<Path>) -> Result<Image, ImageError> {
    let mut file = std::fs::File::open(path).map_err(|e| ImageError::Io {
        reason: e.to_string(),
    })?;
    load_from_reader(&mut file)
}

pub(crate) fn decode_error(format: &'static str, e: impl std::fmt::Display) -> ImageError {
    ImageError::Decode {
        format,
        reason: e.to_string(),
    }
}

/// Checks a size read from a file before anything is allocated for it.
pub(crate) fn check_size(
    format: &'static str,
    width: u64,
    height: u64,
) -> Result<(u32, u32), ImageError> {
    if width == 0 || height == 0 {
        return Err(decode_error(format, "the image has a zero side"));
    }
    if width.saturating_mul(height) > crate::image::MAX_PIXELS
        || width > i32::MAX as u64
        || height > i32::MAX as u64
    {
        return Err(ImageError::TooLarge {
            width: width.min(u64::from(u32::MAX)) as u32,
            height: height.min(u64::from(u32::MAX)) as u32,
        });
    }
    Ok((width as u32, height as u32))
}

/// Builds an Argb image from straight-alpha RGBA bytes.
pub(crate) fn argb_from_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<Image, ImageError> {
    let mut img = Image::new(crate::PixelFormat::Argb, width, height, true)?;
    let data = img.data_mut().ok_or(ImageError::NullImage)?;
    for (s, d) in rgba.chunks_exact(4).zip(data.bytes.chunks_exact_mut(4)) {
        crate::pixel::encode(
            crate::PixelFormat::Argb,
            syrp_gfx_api::Colour::from_rgba(s[0], s[1], s[2], s[3]),
            d,
        );
    }
    Ok(img)
}

/// Builds an Rgb image from RGB bytes.
pub(crate) fn rgb_from_rgb(width: u32, height: u32, rgb: &[u8]) -> Result<Image, ImageError> {
    let mut img = Image::new(crate::PixelFormat::Rgb, width, height, true)?;
    let data = img.data_mut().ok_or(ImageError::NullImage)?;
    data.bytes.copy_from_slice(rgb);
    Ok(img)
}

/// The image as straight-alpha RGBA bytes (single-channel images are black with their alpha).
pub(crate) fn to_rgba(image: &Image) -> Result<(u32, u32, Vec<u8>), ImageError> {
    let d = image.data.as_ref().ok_or(ImageError::NullImage)?;
    let n = d.format.bytes_per_pixel();
    let mut out = Vec::new();
    out.try_reserve_exact(d.bytes.len() / n * 4)
        .map_err(|_| ImageError::TooLarge {
            width: d.width,
            height: d.height,
        })?;
    for px in d.bytes.chunks_exact(n) {
        out.extend_from_slice(&crate::pixel::decode(d.format, px).to_rgba());
    }
    Ok((d.width, d.height, out))
}
