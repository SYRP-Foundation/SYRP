// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ImageConvolutionKernel`]: a square kernel applied to images, with a separable Gaussian.

use syrp_geom::Rect;

use crate::{Image, ImageError};

/// A square convolution kernel.
///
/// Pixels outside the source image count as zero (transparent black), so blurred edges fade out
/// (Syrp's choice; JUCE's documentation does not say). Every channel, alpha included, is
/// convolved on the stored (premultiplied) bytes. A Gaussian made by
/// [`create_gaussian_blur`](Self::create_gaussian_blur) is applied as two 1-D passes until a
/// single value is set.
///
/// ```
/// use syrp_image::{Image, ImageConvolutionKernel, PixelFormat};
/// use syrp_gfx_api::Colour;
/// let mut src = Image::new(PixelFormat::Argb, 9, 9, true).unwrap();
/// src.set_pixel_at(4, 4, Colour::WHITE);
/// let mut dest = Image::new(PixelFormat::Argb, 9, 9, true).unwrap();
/// let mut k = ImageConvolutionKernel::new(3).unwrap();
/// k.create_gaussian_blur(1.0);
/// let area = dest.bounds();
/// k.apply_to_image(&mut dest, &src, area);
/// assert!(dest.pixel_at(4, 4).to_rgba()[3] < 255);
/// assert!(dest.pixel_at(5, 4).to_rgba()[3] > 0);
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct ImageConvolutionKernel {
    size: usize,
    values: Vec<f32>,
    /// A 1-D Gaussian whose outer product, times the factor, equals `values`.
    separable: Option<(Vec<f32>, f32)>,
}

impl ImageConvolutionKernel {
    /// An all-zero kernel `size` values on a side (at least 1, at most 1024).
    ///
    /// ```
    /// assert!(syrp_image::ImageConvolutionKernel::new(0).is_err());
    /// assert_eq!(syrp_image::ImageConvolutionKernel::new(5).unwrap().size(), 5);
    /// ```
    pub fn new(size: usize) -> Result<Self, ImageError> {
        if size == 0 || size > 1024 {
            return Err(ImageError::TooLarge {
                width: size as u32,
                height: size as u32,
            });
        }
        Ok(Self {
            size,
            values: vec![0.0; size * size],
            separable: None,
        })
    }

    /// Values on a side.
    ///
    /// ```
    /// assert_eq!(syrp_image::ImageConvolutionKernel::new(3).unwrap().size(), 3);
    /// ```
    pub fn size(&self) -> usize {
        self.size
    }

    /// The value at `x, y` (0 outside the kernel).
    ///
    /// ```
    /// assert_eq!(syrp_image::ImageConvolutionKernel::new(3).unwrap().kernel_value(9, 9), 0.0);
    /// ```
    pub fn kernel_value(&self, x: usize, y: usize) -> f32 {
        if x < self.size && y < self.size {
            self.values[y * self.size + x]
        } else {
            0.0
        }
    }

    /// Sets one value; positions outside the kernel are ignored.
    ///
    /// ```
    /// let mut k = syrp_image::ImageConvolutionKernel::new(3).unwrap();
    /// k.set_kernel_value(1, 1, 2.0);
    /// assert_eq!(k.kernel_value(1, 1), 2.0);
    /// ```
    pub fn set_kernel_value(&mut self, x: usize, y: usize, value: f32) {
        if x < self.size && y < self.size {
            self.values[y * self.size + x] = value;
            self.separable = None;
        }
    }

    /// Sets every value to zero.
    ///
    /// ```
    /// let mut k = syrp_image::ImageConvolutionKernel::new(2).unwrap();
    /// k.set_kernel_value(0, 0, 1.0);
    /// k.clear();
    /// assert_eq!(k.kernel_value(0, 0), 0.0);
    /// ```
    pub fn clear(&mut self) {
        self.values.fill(0.0);
        self.separable = None;
    }

    /// The sum of all values.
    ///
    /// ```
    /// let mut k = syrp_image::ImageConvolutionKernel::new(2).unwrap();
    /// k.set_kernel_value(1, 1, 3.0);
    /// assert_eq!(k.sum(), 3.0);
    /// ```
    pub fn sum(&self) -> f32 {
        self.values.iter().sum()
    }

    /// Scales every value so they add up to `sum`. A kernel that adds up to zero is unchanged.
    ///
    /// ```
    /// let mut k = syrp_image::ImageConvolutionKernel::new(2).unwrap();
    /// k.set_kernel_value(0, 0, 1.0);
    /// k.set_kernel_value(1, 1, 3.0);
    /// k.set_overall_sum(1.0);
    /// assert!((k.sum() - 1.0).abs() < 1e-6);
    /// ```
    pub fn set_overall_sum(&mut self, sum: f32) {
        let current = self.sum();
        if current != 0.0 && current.is_finite() {
            self.rescale_all_values(sum / current);
        }
    }

    /// Multiplies every value by `factor`.
    ///
    /// ```
    /// let mut k = syrp_image::ImageConvolutionKernel::new(2).unwrap();
    /// k.set_kernel_value(0, 0, 2.0);
    /// k.rescale_all_values(0.5);
    /// assert_eq!(k.kernel_value(0, 0), 1.0);
    /// ```
    pub fn rescale_all_values(&mut self, factor: f32) {
        for v in &mut self.values {
            *v *= factor;
        }
        if let Some((_, f)) = &mut self.separable {
            *f *= factor;
        }
    }

    /// Fills the kernel with a Gaussian whose standard deviation is half of `radius` (Syrp's
    /// choice), adding up to 1 within the kernel's size. A radius larger than the kernel is cut
    /// off by it, a smaller one leaves the outer values near zero. A radius of zero or less
    /// (or NaN) gives a single 1 in the centre.
    ///
    /// ```
    /// let mut k = syrp_image::ImageConvolutionKernel::new(5).unwrap();
    /// k.create_gaussian_blur(2.0);
    /// assert!((k.sum() - 1.0).abs() < 1e-5);
    /// assert!(k.kernel_value(2, 2) > k.kernel_value(0, 0));
    /// ```
    pub fn create_gaussian_blur(&mut self, radius: f32) {
        let n = self.size;
        let centre = (n as f32 - 1.0) / 2.0;
        let sigma = if radius.is_nan() {
            0.0
        } else {
            radius.max(0.0) / 2.0
        };
        let mut w: Vec<f32> = (0..n)
            .map(|i| {
                let d = i as f32 - centre;
                if sigma > 0.0 {
                    (-(d * d) / (2.0 * sigma * sigma)).exp()
                } else if d.abs() < 0.5 {
                    1.0
                } else {
                    0.0
                }
            })
            .collect();
        let total: f32 = w.iter().sum();
        if total > 0.0 {
            for v in &mut w {
                *v /= total;
            }
        }
        for y in 0..n {
            for x in 0..n {
                self.values[y * n + x] = w[x] * w[y];
            }
        }
        self.separable = Some((w, 1.0));
    }

    /// Convolves `source` into `dest` over `area` (clipped to both images). Pixels of `dest`
    /// outside `area` are untouched. The images must have the same format; if not, nothing is
    /// written. The kernel is centred on each pixel.
    ///
    /// ```
    /// use syrp_image::{Image, ImageConvolutionKernel, PixelFormat};
    /// let src = Image::new(PixelFormat::Rgb, 4, 4, true).unwrap();
    /// let mut dest = src.clone();
    /// let mut k = ImageConvolutionKernel::new(1).unwrap();
    /// k.set_kernel_value(0, 0, 1.0);
    /// k.apply_to_image(&mut dest, &src, src.bounds());
    /// ```
    pub fn apply_to_image(&self, dest: &mut Image, source: &Image, area: Rect<i32>) {
        let (Some(s), Some(dd)) = (source.data.as_ref(), dest.data.as_ref()) else {
            return;
        };
        if s.format != dd.format {
            return;
        }
        let area = area
            .intersection(&source.bounds())
            .intersection(&dest.bounds());
        if area.is_empty() {
            return;
        }
        let (n, stride, w, h) = (
            s.format.bytes_per_pixel(),
            s.stride(),
            s.width as i32,
            s.height as i32,
        );
        let src = &s.bytes;
        let half = (self.size as i32 - 1) / 2;
        let out = match &self.separable {
            Some((taps, factor)) => {
                // Horizontal pass over every source row the vertical pass will read.
                let (y0, y1) = (
                    (area.y() - half).max(0),
                    (area.y() + area.height() + half).min(h),
                );
                let rows = (y1 - y0) as usize;
                let aw = area.width() as usize;
                let mut mid = vec![0f32; rows * aw * n];
                for (ry, y) in (y0..y1).enumerate() {
                    for (rx, x) in (area.x()..area.x() + area.width()).enumerate() {
                        for (t, wt) in taps.iter().enumerate() {
                            let sx = x + t as i32 - half;
                            if (0..w).contains(&sx) {
                                let at = y as usize * stride + sx as usize * n;
                                for c in 0..n {
                                    mid[(ry * aw + rx) * n + c] += wt * f32::from(src[at + c]);
                                }
                            }
                        }
                    }
                }
                let mut out = vec![0f32; aw * area.height() as usize * n];
                for oy in 0..area.height() {
                    for rx in 0..aw {
                        for (t, wt) in taps.iter().enumerate() {
                            let sy = area.y() + oy + t as i32 - half;
                            if (y0..y1).contains(&sy) {
                                let at = ((sy - y0) as usize * aw + rx) * n;
                                for c in 0..n {
                                    out[(oy as usize * aw + rx) * n + c] +=
                                        wt * factor * mid[at + c];
                                }
                            }
                        }
                    }
                }
                out
            }
            None => {
                let mut out = vec![0f32; area.width() as usize * area.height() as usize * n];
                for oy in 0..area.height() {
                    for ox in 0..area.width() {
                        for ky in 0..self.size {
                            let sy = area.y() + oy + ky as i32 - half;
                            if !(0..h).contains(&sy) {
                                continue;
                            }
                            for kx in 0..self.size {
                                let sx = area.x() + ox + kx as i32 - half;
                                if !(0..w).contains(&sx) {
                                    continue;
                                }
                                let k = self.values[ky * self.size + kx];
                                let at = sy as usize * stride + sx as usize * n;
                                for c in 0..n {
                                    out[((oy * area.width() + ox) as usize) * n + c] +=
                                        k * f32::from(src[at + c]);
                                }
                            }
                        }
                    }
                }
                out
            }
        };
        let Some(d) = dest.data_mut() else { return };
        let dstride = d.stride();
        for oy in 0..area.height() as usize {
            for ox in 0..area.width() as usize {
                let at = (area.y() as usize + oy) * dstride + (area.x() as usize + ox) * n;
                for c in 0..n {
                    d.bytes[at + c] = (out[(oy * area.width() as usize + ox) * n + c] + 0.5)
                        .clamp(0.0, 255.0) as u8;
                }
            }
        }
        if d.format == crate::PixelFormat::Argb {
            for px in d.bytes.chunks_exact_mut(4) {
                let a = px[3];
                px[..3].iter_mut().for_each(|c| *c = (*c).min(a));
            }
        }
    }
}
