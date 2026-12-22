// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! CPU images for Syrp (master plan §4.6 and §5.7).
//!
//! - [`Image`]: shared, copy-on-write pixels in a [`PixelFormat`] (premultiplied ARGB, RGB or
//!   single-channel alpha), with [`BitmapData`] for direct access and [`PixelArgb`],
//!   [`PixelRgb`] and [`PixelAlpha`] as pixel views;
//! - [`ImageRegistry`]: gives pixel data an [`ImageHandle`](syrp_gfx_api::ImageHandle) that a
//!   renderer resolves back to read-only [`ImagePixels`].
//!
//! ```
//! use syrp_image::{Image, ImageRegistry, PixelFormat};
//! let img = Image::new(PixelFormat::Argb, 16, 16, true).unwrap();
//! let reg = ImageRegistry::new();
//! let handle = reg.handle_for(&img).unwrap();
//! assert_eq!(reg.resolve(handle).unwrap().width(), 16);
//! ```

mod bitmap;
mod cache;
mod codec;
mod effects;
mod error;
mod gif;
mod image;
mod jpeg;
mod kernel;
mod ops;
mod pixel;
mod png;
mod registry;
mod webp;

pub use bitmap::{BitmapAccess, BitmapData};
pub use cache::{Clock, ImageCache, ManualClock, SystemClock};
pub use codec::{ImageFormat, find_format_for, load_from_bytes, load_from_path, load_from_reader};
pub use effects::{DropShadow, DropShadowEffect, GlowEffect, ImageEffectFilter};
pub use error::ImageError;
pub use gif::GifFormat;
pub use image::Image;
pub use jpeg::JpegFormat;
pub use kernel::ImageConvolutionKernel;
pub use pixel::{PixelAlpha, PixelArgb, PixelFormat, PixelRgb};
pub use png::PngFormat;
pub use registry::{ImagePixels, ImageRegistry};
pub use webp::WebpFormat;
