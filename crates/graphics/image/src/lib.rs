// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! CPU images for Syrp (master plan §4.6 and §5.7).
//!
//! - [`Image`]: shared, copy-on-write pixels in a [`PixelFormat`] (premultiplied ARGB, RGB or
//!   single-channel alpha), with [`PixelArgb`], [`PixelRgb`] and [`PixelAlpha`] as pixel views.
//!
//! ```
//! use syrp_image::{Image, PixelFormat};
//! let img = Image::new(PixelFormat::Argb, 16, 16, true).unwrap();
//! assert_eq!((img.width(), img.height()), (16, 16));
//! ```

mod error;
mod image;
mod pixel;

pub use error::ImageError;
pub use image::Image;
pub use pixel::{PixelAlpha, PixelArgb, PixelFormat, PixelRgb};
