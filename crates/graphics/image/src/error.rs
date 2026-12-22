// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ImageError`] and its `SYRP-IMAGE-*` codes (catalogued in `errors/image.toml`).

use std::fmt;

use syrp_error::{Diagnostic, ErrorCode};

/// Why an image could not be made or accessed.
///
/// ```
/// use syrp_error::Diagnostic;
/// use syrp_image::{Image, ImageError, PixelFormat};
/// let err = Image::new(PixelFormat::Argb, 0, 4, true).unwrap_err();
/// assert!(matches!(err, ImageError::ZeroSize { .. }));
/// assert_eq!(err.code().as_str(), "SYRP-IMAGE-0001");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ImageError {
    /// A width or height of zero was asked for (`SYRP-IMAGE-0001`).
    #[non_exhaustive]
    ZeroSize {
        /// The width asked for.
        width: u32,
        /// The height asked for.
        height: u32,
    },
    /// The pixel data would be larger than Syrp allows or than memory can hold
    /// (`SYRP-IMAGE-0002`).
    #[non_exhaustive]
    TooLarge {
        /// The width asked for.
        width: u32,
        /// The height asked for.
        height: u32,
    },
    /// A rectangle does not lie inside the image, or is empty (`SYRP-IMAGE-0003`).
    #[non_exhaustive]
    OutOfBounds {
        /// What was asked for, as `x, y, width, height`.
        rect: [i32; 4],
        /// The image's width and height.
        size: [u32; 2],
    },
    /// The operation needs pixels, but the image is null (`SYRP-IMAGE-0004`).
    NullImage,
    /// The file is damaged or not valid for its format (`SYRP-IMAGE-0100`).
    #[non_exhaustive]
    Decode {
        /// The format that was being read.
        format: &'static str,
        /// What was wrong.
        reason: String,
    },
    /// No known format recognises the data (`SYRP-IMAGE-0101`).
    UnknownFormat,
    /// The format cannot do what was asked (`SYRP-IMAGE-0102`).
    #[non_exhaustive]
    Unsupported {
        /// The format asked.
        format: &'static str,
        /// What it cannot do.
        what: &'static str,
    },
    /// Reading or writing failed (`SYRP-IMAGE-0103`).
    #[non_exhaustive]
    Io {
        /// The system's reason.
        reason: String,
    },
}

impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroSize { width, height } => {
                write!(
                    f,
                    "an image cannot be {width} x {height}: both sides need a pixel"
                )
            }
            Self::TooLarge { width, height } => {
                write!(f, "an image of {width} x {height} pixels is too large")
            }
            Self::OutOfBounds { rect, size } => write!(
                f,
                "rectangle {},{} {}x{} is not inside the {}x{} image",
                rect[0], rect[1], rect[2], rect[3], size[0], size[1]
            ),
            Self::NullImage => write!(f, "the image is null and has no pixels"),
            Self::Decode { format, reason } => write!(f, "cannot decode {format}: {reason}"),
            Self::UnknownFormat => write!(f, "the data is not in a known image format"),
            Self::Unsupported { format, what } => write!(f, "{format} cannot {what}"),
            Self::Io { reason } => write!(f, "image input or output failed: {reason}"),
        }
    }
}

impl std::error::Error for ImageError {}

impl Diagnostic for ImageError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::ZeroSize { .. } => "SYRP-IMAGE-0001",
            Self::TooLarge { .. } => "SYRP-IMAGE-0002",
            Self::OutOfBounds { .. } => "SYRP-IMAGE-0003",
            Self::NullImage => "SYRP-IMAGE-0004",
            Self::Decode { .. } => "SYRP-IMAGE-0100",
            Self::UnknownFormat => "SYRP-IMAGE-0101",
            Self::Unsupported { .. } => "SYRP-IMAGE-0102",
            Self::Io { .. } => "SYRP-IMAGE-0103",
        })
    }
}
