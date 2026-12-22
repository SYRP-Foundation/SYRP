// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Whole-image operations: desaturate, format conversion, rescale and clip.

use syrp_geom::Rect;
use syrp_gfx_api::ResamplingQuality;

use crate::image::PixelData;
use crate::pixel::{decode, encode};
use crate::{Image, ImageError, PixelFormat};

impl Image {
    /// Turns colour into grey, in place. Weights are 0.299, 0.587 and 0.114 on the stored
    /// channels (Syrp's choice; JUCE's documentation names none). Single-channel images are
    /// unchanged.
    ///
    /// ```
    /// use syrp_image::{Image, PixelFormat};
    /// let mut img = Image::new(PixelFormat::Rgb, 1, 1, true).unwrap();
    /// img.set_pixel_at(0, 0, syrp_gfx_api::Colour::from_rgba(255, 0, 0, 255));
    /// img.desaturate();
    /// let [r, g, b, _] = img.pixel_at(0, 0).to_rgba();
    /// assert!(r == g && g == b && r == 76);
    /// ```
    pub fn desaturate(&mut self) {
        let Some(d) = self.data_mut() else { return };
        let bpp = d.format.bytes_per_pixel();
        if bpp == 1 {
            return;
        }
        for px in d.bytes.chunks_exact_mut(bpp) {
            let y = (f32::from(px[0]) * 0.299
                + f32::from(px[1]) * 0.587
                + f32::from(px[2]) * 0.114
                + 0.5) as u8;
            px[..3].fill(y);
        }
    }

    /// A copy in another format; `self` is returned (shared) if it already has it.
    ///
    /// Argb to Rgb composites over black; Rgb to Argb is opaque; to single-channel keeps alpha
    /// (opaque for Rgb); single-channel to colour is black with that alpha (Syrp's choices).
    ///
    /// ```
    /// use syrp_image::{Image, PixelFormat};
    /// let mut a = Image::new(PixelFormat::Argb, 1, 1, true).unwrap();
    /// a.set_pixel_at(0, 0, syrp_gfx_api::Colour::from_rgba(255, 255, 255, 128));
    /// let rgb = a.converted_to_format(PixelFormat::Rgb);
    /// assert_eq!(rgb.pixel_at(0, 0).to_rgba(), [128, 128, 128, 255]);
    /// ```
    pub fn converted_to_format(&self, format: PixelFormat) -> Image {
        let Some(src) = self.data.as_ref() else {
            return Image::null();
        };
        if src.format == format {
            return self.clone();
        }
        let mut out = PixelData {
            id: 0,
            format,
            width: src.width,
            height: src.height,
            bytes: vec![
                0;
                src.bytes.len() / src.format.bytes_per_pixel() * format.bytes_per_pixel()
            ],
        };
        let (sb, db) = (src.format.bytes_per_pixel(), format.bytes_per_pixel());
        for (s, d) in src
            .bytes
            .chunks_exact(sb)
            .zip(out.bytes.chunks_exact_mut(db))
        {
            let c = decode(src.format, s);
            encode(format, c, d);
        }
        Image::from_data(fresh(out))
    }

    /// A copy of `rect`'s pixels (clipped to the image) as a new image (Syrp's choice: JUCE's
    /// clipped image may refer to the original, ours never does).
    ///
    /// ```
    /// use syrp_image::{Image, PixelFormat};
    /// use syrp_geom::Rect;
    /// let img = Image::new(PixelFormat::Argb, 8, 8, true).unwrap();
    /// let part = img.clipped(Rect::new(2, 2, 4, 3)).unwrap();
    /// assert_eq!((part.width(), part.height()), (4, 3));
    /// ```
    pub fn clipped(&self, rect: Rect<i32>) -> Result<Image, ImageError> {
        let src = self.data.as_ref().ok_or(ImageError::NullImage)?;
        let r = rect.intersection(&self.bounds());
        if r.is_empty() {
            return Err(ImageError::OutOfBounds {
                rect: [rect.x(), rect.y(), rect.width(), rect.height()],
                size: [src.width, src.height],
            });
        }
        let mut out = Image::new(src.format, r.width() as u32, r.height() as u32, true)?;
        let bpp = src.format.bytes_per_pixel();
        let dst = out.data_mut().ok_or(ImageError::NullImage)?;
        let row = r.width() as usize * bpp;
        for y in 0..r.height() as usize {
            let from = (r.y() as usize + y) * src.stride() + r.x() as usize * bpp;
            dst.bytes[y * row..(y + 1) * row].copy_from_slice(&src.bytes[from..from + row]);
        }
        Ok(out)
    }

    /// A copy resampled to `width` x `height`. Low is nearest neighbour, Medium bilinear and
    /// High bicubic (Catmull-Rom), all on the stored (premultiplied) channels.
    ///
    /// ```
    /// use syrp_image::{Image, PixelFormat};
    /// use syrp_gfx_api::ResamplingQuality;
    /// let img = Image::new(PixelFormat::Argb, 4, 4, true).unwrap();
    /// let big = img.rescaled(8, 6, ResamplingQuality::Medium).unwrap();
    /// assert_eq!((big.width(), big.height()), (8, 6));
    /// ```
    pub fn rescaled(
        &self,
        width: u32,
        height: u32,
        quality: ResamplingQuality,
    ) -> Result<Image, ImageError> {
        let src = self.data.as_ref().ok_or(ImageError::NullImage)?;
        let mut out = Image::new(src.format, width, height, true)?;
        let dst = out.data_mut().ok_or(ImageError::NullImage)?;
        let n = src.format.bytes_per_pixel();
        let (sw, sh) = (src.width as i64, src.height as i64);
        let at = |x: i64, y: i64, c: usize| -> f32 {
            let (x, y) = (x.clamp(0, sw - 1), y.clamp(0, sh - 1));
            f32::from(src.bytes[(y * sw + x) as usize * n + c])
        };
        let sx = f64::from(src.width) / f64::from(width);
        let sy = f64::from(src.height) / f64::from(height);
        for y in 0..height as usize {
            let fy = (y as f64 + 0.5) * sy - 0.5;
            for x in 0..width as usize {
                let fx = (x as f64 + 0.5) * sx - 0.5;
                for c in 0..n {
                    let v = match quality {
                        ResamplingQuality::Low => at(
                            ((x as f64 + 0.5) * sx) as i64,
                            ((y as f64 + 0.5) * sy) as i64,
                            c,
                        ),
                        ResamplingQuality::Medium => bilinear(fx, fy, |a, b| at(a, b, c)),
                        _ => bicubic(fx, fy, |a, b| at(a, b, c)),
                    };
                    dst.bytes[(y * width as usize + x) * n + c] = (v + 0.5).clamp(0.0, 255.0) as u8;
                }
            }
        }
        // Bicubic overshoot could push a premultiplied colour above its alpha; pull it back.
        if dst.format == PixelFormat::Argb {
            for px in dst.bytes.chunks_exact_mut(4) {
                let a = px[3];
                for c in &mut px[..3] {
                    *c = (*c).min(a);
                }
            }
        }
        Ok(out)
    }
}

fn fresh(mut d: PixelData) -> PixelData {
    d.id = crate::image::next_id();
    d
}

fn bilinear(fx: f64, fy: f64, at: impl Fn(i64, i64) -> f32) -> f32 {
    let (x0, y0) = (fx.floor(), fy.floor());
    let (tx, ty) = ((fx - x0) as f32, (fy - y0) as f32);
    let (x0, y0) = (x0 as i64, y0 as i64);
    let top = at(x0, y0) * (1.0 - tx) + at(x0 + 1, y0) * tx;
    let bottom = at(x0, y0 + 1) * (1.0 - tx) + at(x0 + 1, y0 + 1) * tx;
    top * (1.0 - ty) + bottom * ty
}

fn cubic(t: f32, p: [f32; 4]) -> f32 {
    0.5 * (2.0 * p[1]
        + (p[2] - p[0]) * t
        + (2.0 * p[0] - 5.0 * p[1] + 4.0 * p[2] - p[3]) * t * t
        + (3.0 * p[1] - p[0] - 3.0 * p[2] + p[3]) * t * t * t)
}

fn bicubic(fx: f64, fy: f64, at: impl Fn(i64, i64) -> f32) -> f32 {
    let (x0, y0) = (fx.floor(), fy.floor());
    let (tx, ty) = ((fx - x0) as f32, (fy - y0) as f32);
    let (x0, y0) = (x0 as i64, y0 as i64);
    let mut col = [0.0; 4];
    for (j, v) in col.iter_mut().enumerate() {
        let y = y0 + j as i64 - 1;
        *v = cubic(tx, [at(x0 - 1, y), at(x0, y), at(x0 + 1, y), at(x0 + 2, y)]);
    }
    cubic(ty, col)
}
