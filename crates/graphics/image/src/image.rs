// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`Image`]: shared pixel data with copy-on-write.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use syrp_geom::Rect;
use syrp_gfx_api::Colour;

use crate::pixel::{decode, encode, premultiply};
use crate::{ImageError, PixelFormat};

/// Most pixels one image may hold (Syrp's choice); larger sizes are `SYRP-IMAGE-0002`.
pub(crate) const MAX_PIXELS: u64 = 1 << 28;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub(crate) fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

/// Pixel storage shared by every copy of an [`Image`].
#[derive(Debug)]
pub(crate) struct PixelData {
    pub(crate) id: u64,
    pub(crate) format: PixelFormat,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) bytes: Vec<u8>,
}

impl PixelData {
    fn alloc(format: PixelFormat, width: u32, height: u32) -> Result<Self, ImageError> {
        if width == 0 || height == 0 {
            return Err(ImageError::ZeroSize { width, height });
        }
        let too_large = ImageError::TooLarge { width, height };
        let pixels = u64::from(width) * u64::from(height);
        if pixels > MAX_PIXELS || width > i32::MAX as u32 || height > i32::MAX as u32 {
            return Err(too_large);
        }
        let len = pixels as usize * format.bytes_per_pixel();
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).map_err(|_| too_large)?;
        bytes.resize(len, 0);
        Ok(Self {
            id: next_id(),
            format,
            width,
            height,
            bytes,
        })
    }

    pub(crate) fn stride(&self) -> usize {
        self.width as usize * self.format.bytes_per_pixel()
    }
}

/// A rectangle of pixels in one of three [`PixelFormat`]s.
///
/// Copies are cheap: they share the pixel data. The first write through a shared copy (or one
/// that something else can still see) first makes a
/// private copy, so other copies never see the change. A default `Image` is null.
///
/// ```
/// use syrp_image::{Image, PixelFormat};
/// use syrp_gfx_api::Colour;
/// let mut a = Image::new(PixelFormat::Argb, 4, 4, true).unwrap();
/// let b = a.clone();
/// a.set_pixel_at(1, 1, Colour::WHITE);
/// assert_eq!(a.pixel_at(1, 1), Colour::WHITE);
/// assert_eq!(b.pixel_at(1, 1), Colour::TRANSPARENT);
/// ```
#[derive(Clone, Debug, Default)]
pub struct Image {
    pub(crate) data: Option<Arc<PixelData>>,
}

impl Image {
    /// The null image: no pixels, size 0 x 0.
    ///
    /// ```
    /// assert!(syrp_image::Image::null().is_null());
    /// ```
    pub fn null() -> Self {
        Self { data: None }
    }

    /// Makes an image. The pixels start as zero bytes (transparent black, or black for Rgb)
    /// whether or not `clear` is set: safe Rust has no uninitialised memory, so `clear` is kept
    /// only for parity with JUCE.
    ///
    /// ```
    /// use syrp_image::{Image, PixelFormat};
    /// let img = Image::new(PixelFormat::Rgb, 3, 2, true).unwrap();
    /// assert_eq!((img.width(), img.height()), (3, 2));
    /// assert!(Image::new(PixelFormat::Rgb, u32::MAX, u32::MAX, true).is_err());
    /// ```
    pub fn new(
        format: PixelFormat,
        width: u32,
        height: u32,
        clear: bool,
    ) -> Result<Self, ImageError> {
        let _ = clear;
        Ok(Self::from_data(PixelData::alloc(format, width, height)?))
    }

    pub(crate) fn from_data(data: PixelData) -> Self {
        Self {
            data: Some(Arc::new(data)),
        }
    }

    /// Whether this is the null image.
    ///
    /// ```
    /// assert!(syrp_image::Image::default().is_null());
    /// ```
    pub fn is_null(&self) -> bool {
        self.data.is_none()
    }

    /// Width in pixels (0 when null).
    ///
    /// ```
    /// assert_eq!(syrp_image::Image::null().width(), 0);
    /// ```
    pub fn width(&self) -> u32 {
        self.data.as_ref().map_or(0, |d| d.width)
    }

    /// Height in pixels (0 when null).
    ///
    /// ```
    /// assert_eq!(syrp_image::Image::null().height(), 0);
    /// ```
    pub fn height(&self) -> u32 {
        self.data.as_ref().map_or(0, |d| d.height)
    }

    /// The pixel format, or `None` when null.
    ///
    /// ```
    /// assert_eq!(syrp_image::Image::null().format(), None);
    /// ```
    pub fn format(&self) -> Option<PixelFormat> {
        self.data.as_ref().map(|d| d.format)
    }

    /// `0, 0, width, height`.
    ///
    /// ```
    /// use syrp_image::{Image, PixelFormat};
    /// let img = Image::new(PixelFormat::Argb, 5, 6, true).unwrap();
    /// assert_eq!(img.bounds(), syrp_geom::Rect::new(0, 0, 5, 6));
    /// ```
    pub fn bounds(&self) -> Rect<i32> {
        Rect::new(0, 0, self.width() as i32, self.height() as i32)
    }

    /// A number naming this image's pixel data: copies share it, a private copy made by a write
    /// gets a new one, and no number is ever reused in the process. `None` for a null image.
    ///
    /// ```
    /// use syrp_image::{Image, PixelFormat};
    /// let a = Image::new(PixelFormat::Argb, 2, 2, true).unwrap();
    /// assert_eq!(a.data_id(), a.clone().data_id());
    /// assert_ne!(a.data_id(), Image::new(PixelFormat::Argb, 2, 2, true).unwrap().data_id());
    /// ```
    pub fn data_id(&self) -> Option<u64> {
        self.data.as_ref().map(|d| d.id)
    }

    /// Whether another `Image` (a copy) shares this one's pixel data.
    ///
    /// ```
    /// use syrp_image::{Image, PixelFormat};
    /// let a = Image::new(PixelFormat::Argb, 2, 2, true).unwrap();
    /// let b = a.clone();
    /// assert!(a.is_shared());
    /// drop(b);
    /// assert!(!a.is_shared());
    /// ```
    pub fn is_shared(&self) -> bool {
        self.data.as_ref().is_some_and(|d| Arc::strong_count(d) > 1)
    }

    /// Whether `self` and `other` share the same pixel data.
    ///
    /// ```
    /// use syrp_image::{Image, PixelFormat};
    /// let a = Image::new(PixelFormat::Argb, 2, 2, true).unwrap();
    /// assert!(a.shares_data_with(&a.clone()));
    /// ```
    pub fn shares_data_with(&self, other: &Image) -> bool {
        match (&self.data, &other.data) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    /// Makes the pixel data private to this image if anyone else (a copy, a registry) can
    /// still see it. Does nothing when it is already private.
    ///
    /// ```
    /// use syrp_image::{Image, PixelFormat};
    /// let mut a = Image::new(PixelFormat::Argb, 2, 2, true).unwrap();
    /// let b = a.clone();
    /// a.duplicate_if_shared();
    /// assert!(!a.shares_data_with(&b));
    /// ```
    pub fn duplicate_if_shared(&mut self) {
        let Some(arc) = self.data.as_mut() else {
            return;
        };
        if Arc::get_mut(arc).is_some() {
            return;
        }
        let copy = PixelData {
            id: next_id(),
            format: arc.format,
            width: arc.width,
            height: arc.height,
            bytes: arc.bytes.clone(),
        };
        *arc = Arc::new(copy);
    }

    /// Private mutable access to the pixel data.
    pub(crate) fn data_mut(&mut self) -> Option<&mut PixelData> {
        self.duplicate_if_shared();
        self.data.as_mut().and_then(Arc::get_mut)
    }

    /// The colour at `x, y` (straight alpha); transparent for a null image or a point outside.
    ///
    /// ```
    /// use syrp_image::{Image, PixelFormat};
    /// let img = Image::new(PixelFormat::Argb, 2, 2, true).unwrap();
    /// assert_eq!(img.pixel_at(9, 9), syrp_gfx_api::Colour::TRANSPARENT);
    /// ```
    pub fn pixel_at(&self, x: i32, y: i32) -> Colour {
        let Some(d) = self.data.as_ref() else {
            return Colour::TRANSPARENT;
        };
        if x < 0 || y < 0 || x as u32 >= d.width || y as u32 >= d.height {
            return Colour::TRANSPARENT;
        }
        let bpp = d.format.bytes_per_pixel();
        let at = y as usize * d.stride() + x as usize * bpp;
        decode(d.format, &d.bytes[at..at + bpp])
    }

    /// Sets the pixel at `x, y`; a point outside the image is ignored. Rgb images composite the
    /// colour over black; single-channel images keep only its alpha.
    ///
    /// ```
    /// use syrp_image::{Image, PixelFormat};
    /// let mut img = Image::new(PixelFormat::SingleChannel, 2, 2, true).unwrap();
    /// img.set_pixel_at(0, 1, syrp_gfx_api::Colour::from_rgba(9, 9, 9, 77));
    /// assert_eq!(img.pixel_at(0, 1).to_rgba()[3], 77);
    /// ```
    pub fn set_pixel_at(&mut self, x: i32, y: i32, colour: Colour) {
        if x < 0 || y < 0 || x as u32 >= self.width() || y as u32 >= self.height() {
            return;
        }
        let Some(d) = self.data_mut() else { return };
        let bpp = d.format.bytes_per_pixel();
        let at = y as usize * d.stride() + x as usize * bpp;
        let format = d.format;
        encode(format, colour, &mut d.bytes[at..at + bpp]);
    }

    /// Fills `rect` (clipped to the image) with `colour`.
    ///
    /// ```
    /// use syrp_image::{Image, PixelFormat};
    /// use syrp_geom::Rect;
    /// let mut img = Image::new(PixelFormat::Argb, 4, 4, true).unwrap();
    /// img.clear(Rect::new(1, 1, 2, 2), syrp_gfx_api::Colour::WHITE);
    /// assert_eq!(img.pixel_at(2, 2), syrp_gfx_api::Colour::WHITE);
    /// assert_eq!(img.pixel_at(3, 3), syrp_gfx_api::Colour::TRANSPARENT);
    /// ```
    pub fn clear(&mut self, rect: Rect<i32>, colour: Colour) {
        let r = rect.intersection(&self.bounds());
        if r.is_empty() {
            return;
        }
        let Some(d) = self.data_mut() else { return };
        let bpp = d.format.bytes_per_pixel();
        let mut px = [0u8; 4];
        encode(d.format, colour, &mut px);
        let stride = d.stride();
        for y in r.y()..r.y() + r.height() {
            for x in r.x()..r.x() + r.width() {
                let at = y as usize * stride + x as usize * bpp;
                d.bytes[at..at + bpp].copy_from_slice(&px[..bpp]);
            }
        }
    }

    /// Multiplies the alpha of one pixel by `factor` (clamped to 0 or more). Images without
    /// alpha are unchanged.
    ///
    /// ```
    /// use syrp_image::{Image, PixelFormat};
    /// let mut img = Image::new(PixelFormat::Argb, 1, 1, true).unwrap();
    /// img.set_pixel_at(0, 0, syrp_gfx_api::Colour::WHITE);
    /// img.multiply_alpha_at(0, 0, 0.5);
    /// assert_eq!(img.pixel_at(0, 0).to_rgba()[3], 128);
    /// ```
    pub fn multiply_alpha_at(&mut self, x: i32, y: i32, factor: f32) {
        if x < 0 || y < 0 || x as u32 >= self.width() || y as u32 >= self.height() {
            return;
        }
        let Some(d) = self.data_mut() else { return };
        let bpp = d.format.bytes_per_pixel();
        let at = y as usize * d.stride() + x as usize * bpp;
        scale_alpha(d.format, &mut d.bytes[at..at + bpp], factor);
    }

    /// Multiplies the alpha of every pixel by `factor` (clamped to 0 or more).
    ///
    /// ```
    /// use syrp_image::{Image, PixelFormat};
    /// let mut img = Image::new(PixelFormat::SingleChannel, 2, 1, true).unwrap();
    /// img.set_pixel_at(0, 0, syrp_gfx_api::Colour::WHITE);
    /// img.multiply_all_alphas(0.5);
    /// assert_eq!(img.pixel_at(0, 0).to_rgba()[3], 128);
    /// ```
    pub fn multiply_all_alphas(&mut self, factor: f32) {
        let Some(d) = self.data_mut() else { return };
        let format = d.format;
        for px in d.bytes.chunks_exact_mut(format.bytes_per_pixel()) {
            scale_alpha(format, px, factor);
        }
    }
}

fn scale_alpha(format: PixelFormat, px: &mut [u8], factor: f32) {
    let f = if factor.is_nan() {
        0.0
    } else {
        factor.max(0.0)
    };
    let scale = |v: u8| (f32::from(v) * f + 0.5).clamp(0.0, 255.0) as u8;
    match format {
        PixelFormat::Rgb => {}
        PixelFormat::SingleChannel => px[0] = scale(px[0]),
        PixelFormat::Argb => {
            let a = scale(px[3]);
            // Colour channels are premultiplied, so they shrink with alpha. Scale from the old
            // alpha so the straight colour is unchanged.
            let old = px[3];
            for c in &mut px[..3] {
                *c = if old == 0 {
                    0
                } else {
                    premultiply(crate::pixel::unpremultiply(*c, old), a)
                };
            }
            px[3] = a;
        }
    }
}
