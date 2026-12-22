// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`BitmapData`]: direct access to a rectangle of an image's bytes.

use syrp_geom::Rect;
use syrp_gfx_api::Colour;

use crate::pixel::{decode, encode};
use crate::{Image, ImageError, PixelFormat};

/// What a [`BitmapData`] will do with the pixels.
///
/// ```
/// assert_ne!(syrp_image::BitmapAccess::ReadOnly, syrp_image::BitmapAccess::ReadWrite);
/// ```
#[doc(alias = "BitmapData::ReadWriteMode")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BitmapAccess {
    /// Pixels are only read.
    ReadOnly,
    /// Pixels are written; their old values are still there (Syrp's choice, safe Rust has no
    /// undefined contents).
    WriteOnly,
    /// Pixels are read and written.
    ReadWrite,
}

enum Bytes<'a> {
    Shared(&'a [u8]),
    Unique(&'a mut [u8]),
}

/// Access to a rectangle of an [`Image`]'s bytes, with its line and pixel strides.
///
/// Writing through a `BitmapData` first makes the image's pixel data private, so copies of the
/// image are not changed.
///
/// ```
/// use syrp_image::{BitmapAccess, BitmapData, Image, PixelFormat};
/// use syrp_geom::Rect;
/// let mut img = Image::new(PixelFormat::Argb, 4, 4, true).unwrap();
/// let mut bits = BitmapData::write(&mut img, Rect::new(1, 1, 2, 2), BitmapAccess::ReadWrite).unwrap();
/// bits.set_pixel(0, 0, syrp_gfx_api::Colour::WHITE);
/// assert_eq!((bits.width(), bits.pixel_stride(), bits.line_stride()), (2, 4, 16));
/// drop(bits);
/// assert_eq!(img.pixel_at(1, 1), syrp_gfx_api::Colour::WHITE);
/// ```
#[doc(alias = "Image::BitmapData")]
pub struct BitmapData<'a> {
    bytes: Bytes<'a>,
    format: PixelFormat,
    rect: Rect<i32>,
    line_stride: usize,
}

fn check(image: &Image, rect: Rect<i32>) -> Result<(), ImageError> {
    if image.is_null() {
        return Err(ImageError::NullImage);
    }
    if rect.is_empty() || rect.intersection(&image.bounds()) != rect {
        return Err(ImageError::OutOfBounds {
            rect: [rect.x(), rect.y(), rect.width(), rect.height()],
            size: [image.width(), image.height()],
        });
    }
    Ok(())
}

impl<'a> BitmapData<'a> {
    /// Read-only access to `rect`, which must be non-empty and inside the image.
    ///
    /// ```
    /// use syrp_image::{BitmapData, Image, PixelFormat};
    /// let img = Image::new(PixelFormat::Rgb, 4, 4, true).unwrap();
    /// let bits = BitmapData::read(&img, img.bounds()).unwrap();
    /// assert_eq!(bits.line(0).len(), 12);
    /// assert!(BitmapData::read(&img, syrp_geom::Rect::new(3, 3, 2, 2)).is_err());
    /// ```
    pub fn read(image: &'a Image, rect: Rect<i32>) -> Result<Self, ImageError> {
        check(image, rect)?;
        let d = image.data.as_ref().ok_or(ImageError::NullImage)?;
        Ok(Self {
            bytes: Bytes::Shared(&d.bytes),
            format: d.format,
            rect,
            line_stride: d.stride(),
        })
    }

    /// Write or read-write access to `rect`. The image's data is made private first.
    ///
    /// ```
    /// use syrp_image::{BitmapAccess, BitmapData, Image, PixelFormat};
    /// let mut img = Image::new(PixelFormat::Argb, 2, 2, true).unwrap();
    /// let copy = img.clone();
    /// let bounds = img.bounds();
    /// let bits = BitmapData::write(&mut img, bounds, BitmapAccess::WriteOnly).unwrap();
    /// drop(bits);
    /// assert!(!img.shares_data_with(&copy));
    /// ```
    pub fn write(
        image: &'a mut Image,
        rect: Rect<i32>,
        access: BitmapAccess,
    ) -> Result<Self, ImageError> {
        check(image, rect)?;
        if access == BitmapAccess::ReadOnly {
            return Self::read(image, rect);
        }
        let d = image.data_mut().ok_or(ImageError::NullImage)?;
        let (format, line_stride) = (d.format, d.stride());
        Ok(Self {
            bytes: Bytes::Unique(&mut d.bytes),
            format,
            rect,
            line_stride,
        })
    }

    /// Width of the accessed rectangle.
    ///
    /// ```
    /// use syrp_image::{BitmapData, Image, PixelFormat};
    /// let img = Image::new(PixelFormat::Rgb, 4, 3, true).unwrap();
    /// assert_eq!(BitmapData::read(&img, img.bounds()).unwrap().width(), 4);
    /// ```
    pub fn width(&self) -> u32 {
        self.rect.width() as u32
    }

    /// Height of the accessed rectangle.
    ///
    /// ```
    /// use syrp_image::{BitmapData, Image, PixelFormat};
    /// let img = Image::new(PixelFormat::Rgb, 4, 3, true).unwrap();
    /// assert_eq!(BitmapData::read(&img, img.bounds()).unwrap().height(), 3);
    /// ```
    pub fn height(&self) -> u32 {
        self.rect.height() as u32
    }

    /// The image's pixel format.
    ///
    /// ```
    /// use syrp_image::{BitmapData, Image, PixelFormat};
    /// let img = Image::new(PixelFormat::Rgb, 1, 1, true).unwrap();
    /// assert_eq!(BitmapData::read(&img, img.bounds()).unwrap().format(), PixelFormat::Rgb);
    /// ```
    pub fn format(&self) -> PixelFormat {
        self.format
    }

    /// Bytes between the starts of two lines.
    ///
    /// ```
    /// use syrp_image::{BitmapData, Image, PixelFormat};
    /// let img = Image::new(PixelFormat::Rgb, 4, 3, true).unwrap();
    /// assert_eq!(BitmapData::read(&img, img.bounds()).unwrap().line_stride(), 12);
    /// ```
    pub fn line_stride(&self) -> usize {
        self.line_stride
    }

    /// Bytes between two pixels on a line.
    ///
    /// ```
    /// use syrp_image::{BitmapData, Image, PixelFormat};
    /// let img = Image::new(PixelFormat::Argb, 1, 1, true).unwrap();
    /// assert_eq!(BitmapData::read(&img, img.bounds()).unwrap().pixel_stride(), 4);
    /// ```
    pub fn pixel_stride(&self) -> usize {
        self.format.bytes_per_pixel()
    }

    fn span(&self, y: u32) -> std::ops::Range<usize> {
        let bpp = self.pixel_stride();
        let start =
            (self.rect.y() as usize + y as usize) * self.line_stride + self.rect.x() as usize * bpp;
        start..start + self.rect.width() as usize * bpp
    }

    fn all(&self) -> &[u8] {
        match &self.bytes {
            Bytes::Shared(b) => b,
            Bytes::Unique(b) => b,
        }
    }

    /// The bytes of line `y` of the rectangle.
    ///
    /// # Panics
    /// If `y >= height()`.
    ///
    /// ```
    /// use syrp_image::{BitmapData, Image, PixelFormat};
    /// let img = Image::new(PixelFormat::Argb, 2, 2, true).unwrap();
    /// assert_eq!(BitmapData::read(&img, img.bounds()).unwrap().line(1).len(), 8);
    /// ```
    pub fn line(&self, y: u32) -> &[u8] {
        assert!(y < self.height(), "line {y} is outside the bitmap");
        &self.all()[self.span(y)]
    }

    /// The bytes of line `y`, mutable; `None` for read-only access.
    ///
    /// # Panics
    /// If `y >= height()`.
    ///
    /// ```
    /// use syrp_image::{BitmapAccess, BitmapData, Image, PixelFormat};
    /// let mut img = Image::new(PixelFormat::SingleChannel, 2, 2, true).unwrap();
    /// let bounds = img.bounds();
    /// let mut bits = BitmapData::write(&mut img, bounds, BitmapAccess::ReadWrite).unwrap();
    /// bits.line_mut(0).unwrap()[1] = 200;
    /// drop(bits);
    /// assert_eq!(img.pixel_at(1, 0).to_rgba()[3], 200);
    /// ```
    pub fn line_mut(&mut self, y: u32) -> Option<&mut [u8]> {
        assert!(y < self.height(), "line {y} is outside the bitmap");
        let span = self.span(y);
        match &mut self.bytes {
            Bytes::Shared(_) => None,
            Bytes::Unique(b) => Some(&mut b[span]),
        }
    }

    /// The straight colour at `x, y` of the rectangle; transparent outside it.
    ///
    /// ```
    /// use syrp_image::{BitmapData, Image, PixelFormat};
    /// let img = Image::new(PixelFormat::Argb, 2, 2, true).unwrap();
    /// let bits = BitmapData::read(&img, img.bounds()).unwrap();
    /// assert_eq!(bits.pixel(5, 5), syrp_gfx_api::Colour::TRANSPARENT);
    /// ```
    pub fn pixel(&self, x: u32, y: u32) -> Colour {
        if x >= self.width() || y >= self.height() {
            return Colour::TRANSPARENT;
        }
        let bpp = self.pixel_stride();
        let line = self.line(y);
        decode(self.format, &line[x as usize * bpp..][..bpp])
    }

    /// Sets the pixel at `x, y` of the rectangle. Returns false (and writes nothing) for
    /// read-only access or a point outside the rectangle.
    ///
    /// ```
    /// use syrp_image::{BitmapData, Image, PixelFormat};
    /// let img = Image::new(PixelFormat::Argb, 2, 2, true).unwrap();
    /// let mut bits = BitmapData::read(&img, img.bounds()).unwrap();
    /// assert!(!bits.set_pixel(0, 0, syrp_gfx_api::Colour::WHITE));
    /// ```
    pub fn set_pixel(&mut self, x: u32, y: u32, colour: Colour) -> bool {
        if x >= self.width() || y >= self.height() {
            return false;
        }
        let (format, bpp) = (self.format, self.pixel_stride());
        match self.line_mut(y) {
            Some(line) => {
                encode(format, colour, &mut line[x as usize * bpp..][..bpp]);
                true
            }
            None => false,
        }
    }
}
