// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ImageEffectFilter`], [`DropShadow`], [`DropShadowEffect`] and [`GlowEffect`].

use syrp_geom::{Point, Rect};
use syrp_gfx_api::Colour;

use crate::{Image, ImageConvolutionKernel, ImageError, PixelFormat};

/// Largest blur radius in pixels; bigger values are clamped (Syrp's choice).
const MAX_RADIUS: f32 = 200.0;

/// An effect that changes a CPU image in place.
///
/// ```
/// use syrp_image::{DropShadowEffect, Image, ImageEffectFilter, PixelFormat};
/// let mut img = Image::new(PixelFormat::Argb, 8, 8, true).unwrap();
/// DropShadowEffect::default().apply(&mut img, 1.0, 1.0);
/// ```
pub trait ImageEffectFilter {
    /// Applies the effect. `scale_factor` scales radii and offsets (a 2x display passes 2.0);
    /// `alpha` is the opacity, 0.0 to 1.0, of the result as a whole (Syrp's choice).
    fn apply(&self, image: &mut Image, scale_factor: f32, alpha: f32);
}

/// The alpha of an image as a single-channel image (opaque for Rgb).
fn alpha_of(image: &Image) -> Result<Image, ImageError> {
    match image.format() {
        None => Err(ImageError::NullImage),
        Some(PixelFormat::Rgb) => {
            let mut a = Image::new(
                PixelFormat::SingleChannel,
                image.width(),
                image.height(),
                true,
            )?;
            a.clear(a.bounds(), Colour::BLACK);
            Ok(a)
        }
        Some(_) => Ok(image.converted_to_format(PixelFormat::SingleChannel)),
    }
}

/// The shadow layer of `mask` (an alpha image): blurred, moved and coloured, same size.
fn shadow_layer(
    mask: &Image,
    colour: Colour,
    radius: f32,
    offset: Point<i32>,
) -> Result<Image, ImageError> {
    let radius = if radius.is_nan() {
        0.0
    } else {
        radius.clamp(0.0, MAX_RADIUS)
    };
    let blurred = if radius > 0.0 {
        let half = (radius * 1.5).ceil() as usize;
        let mut k = ImageConvolutionKernel::new(2 * half + 1)?;
        k.create_gaussian_blur(radius);
        let mut out = Image::new(
            PixelFormat::SingleChannel,
            mask.width(),
            mask.height(),
            true,
        )?;
        let area = out.bounds();
        k.apply_to_image(&mut out, mask, area);
        out
    } else {
        mask.clone()
    };
    let mut layer = Image::new(PixelFormat::Argb, mask.width(), mask.height(), true)?;
    let [r, g, b, ca] = colour.to_rgba();
    for y in 0..mask.height() as i32 {
        for x in 0..mask.width() as i32 {
            let (sx, sy) = (x - offset.x, y - offset.y);
            let a = blurred.pixel_at(sx, sy).to_rgba()[3];
            if a != 0 {
                let alpha = ((u32::from(a) * u32::from(ca) + 127) / 255) as u8;
                layer.set_pixel_at(x, y, Colour::from_rgba(r, g, b, alpha));
            }
        }
    }
    Ok(layer)
}

/// Draws `top` over `bottom` (both the same size), in place on `bottom`.
fn composite_over(bottom: &mut Image, top: &Image) {
    let (Some(t), Some(b)) = (top.data.as_ref(), bottom.data_mut()) else {
        return;
    };
    if t.format != PixelFormat::Argb
        || b.format != PixelFormat::Argb
        || t.bytes.len() != b.bytes.len()
    {
        return;
    }
    for (s, d) in t.bytes.chunks_exact(4).zip(b.bytes.chunks_exact_mut(4)) {
        let inv = 255 - u32::from(s[3]);
        for c in 0..4 {
            d[c] = (u32::from(s[c]) + (u32::from(d[c]) * inv + 127) / 255).min(255) as u8;
        }
    }
}

/// A shadow's colour, blur radius and offset, and the layers it makes.
///
/// The blur is a Gaussian whose standard deviation is half the radius, cut off at three
/// standard deviations (Syrp's choice; JUCE's documentation gives no formula). Layers have the
/// size of the source, so a shadow that falls outside it is cut off.
///
/// ```
/// use syrp_image::{DropShadow, Image, PixelFormat};
/// use syrp_gfx_api::Colour;
/// use syrp_geom::{Point, Rect};
/// let shadow = DropShadow::new(Colour::BLACK, 2.0, Point::new(3, 3));
/// let layer = shadow.render_for_rect(20, 20, Rect::new(4, 4, 6, 6)).unwrap();
/// assert!(layer.pixel_at(9, 9).to_rgba()[3] > 200);
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropShadow {
    /// The shadow's colour; its alpha is the shadow's opacity.
    pub colour: Colour,
    /// Blur radius in pixels (0 means a hard shadow).
    pub radius: f32,
    /// How far the shadow is moved from its source.
    pub offset: Point<i32>,
}

impl DropShadow {
    /// A shadow.
    ///
    /// ```
    /// let s = syrp_image::DropShadow::new(syrp_gfx_api::Colour::BLACK, 4.0, syrp_geom::Point::new(1, 2));
    /// assert_eq!(s.radius, 4.0);
    /// ```
    pub const fn new(colour: Colour, radius: f32, offset: Point<i32>) -> Self {
        Self {
            colour,
            radius,
            offset,
        }
    }

    /// The shadow of `image`'s alpha (opaque for Rgb) as an Argb image of the same size.
    ///
    /// ```
    /// use syrp_image::{DropShadow, Image, PixelFormat};
    /// let mut img = Image::new(PixelFormat::Argb, 8, 8, true).unwrap();
    /// img.set_pixel_at(3, 3, syrp_gfx_api::Colour::WHITE);
    /// let s = DropShadow::new(syrp_gfx_api::Colour::BLACK, 0.0, syrp_geom::Point::new(2, 0));
    /// assert_eq!(s.render_for_image(&img).unwrap().pixel_at(5, 3), syrp_gfx_api::Colour::BLACK);
    /// ```
    pub fn render_for_image(&self, image: &Image) -> Result<Image, ImageError> {
        shadow_layer(&alpha_of(image)?, self.colour, self.radius, self.offset)
    }

    /// The shadow of a solid rectangle on a transparent `width` x `height` canvas.
    ///
    /// ```
    /// let s = syrp_image::DropShadow::new(syrp_gfx_api::Colour::BLACK, 0.0, syrp_geom::Point::new(0, 0));
    /// let layer = s.render_for_rect(4, 4, syrp_geom::Rect::new(1, 1, 2, 2)).unwrap();
    /// assert_eq!(layer.pixel_at(0, 0), syrp_gfx_api::Colour::TRANSPARENT);
    /// ```
    pub fn render_for_rect(
        &self,
        width: u32,
        height: u32,
        rect: Rect<i32>,
    ) -> Result<Image, ImageError> {
        let mut mask = Image::new(PixelFormat::SingleChannel, width, height, true)?;
        mask.clear(rect, Colour::BLACK);
        shadow_layer(&mask, self.colour, self.radius, self.offset)
    }
}

fn scaled(shadow: DropShadow, scale: f32) -> DropShadow {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    DropShadow {
        radius: shadow.radius * s,
        offset: Point::new(
            (shadow.offset.x as f32 * s).round() as i32,
            (shadow.offset.y as f32 * s).round() as i32,
        ),
        ..shadow
    }
}

fn apply_under(shadow: DropShadow, image: &mut Image, scale: f32, alpha: f32) {
    if image.is_null() {
        return;
    }
    let Ok(mut out) = scaled(shadow, scale).render_for_image(image) else {
        return;
    };
    let top = image.converted_to_format(PixelFormat::Argb);
    composite_over(&mut out, &top);
    if image.format() == Some(PixelFormat::Argb) {
        out.multiply_all_alphas(alpha.clamp(0.0, 1.0));
        *image = out;
    } else if image.format() == Some(PixelFormat::Rgb) {
        // The source is opaque everywhere, so it hides the shadow; nothing changes.
    }
}

/// Draws a [`DropShadow`] under an image. Only images with alpha change (an opaque Rgb image
/// hides its own shadow).
///
/// ```
/// use syrp_image::{DropShadow, DropShadowEffect, Image, ImageEffectFilter, PixelFormat};
/// use syrp_gfx_api::Colour;
/// use syrp_geom::Point;
/// let mut img = Image::new(PixelFormat::Argb, 10, 10, true).unwrap();
/// img.set_pixel_at(2, 2, Colour::WHITE);
/// let fx = DropShadowEffect::new(DropShadow::new(Colour::BLACK, 0.0, Point::new(3, 3)));
/// fx.apply(&mut img, 1.0, 1.0);
/// assert_eq!(img.pixel_at(2, 2), Colour::WHITE);
/// assert_eq!(img.pixel_at(5, 5), Colour::BLACK);
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropShadowEffect {
    shadow: DropShadow,
}

impl DropShadowEffect {
    /// An effect that draws `shadow`.
    ///
    /// ```
    /// let _ = syrp_image::DropShadowEffect::new(syrp_image::DropShadow::new(syrp_gfx_api::Colour::BLACK, 1.0, syrp_geom::Point::new(0, 0)));
    /// ```
    pub const fn new(shadow: DropShadow) -> Self {
        Self { shadow }
    }

    /// The shadow it draws.
    ///
    /// ```
    /// assert_eq!(syrp_image::DropShadowEffect::default().shadow().radius, 4.0);
    /// ```
    pub const fn shadow(&self) -> DropShadow {
        self.shadow
    }
}

impl Default for DropShadowEffect {
    /// A black shadow, 4 px blur, 2 px down and right (Syrp's choice).
    fn default() -> Self {
        Self::new(DropShadow::new(
            Colour::from_rgba(0, 0, 0, 128),
            4.0,
            Point::new(2, 2),
        ))
    }
}

impl ImageEffectFilter for DropShadowEffect {
    fn apply(&self, image: &mut Image, scale_factor: f32, alpha: f32) {
        apply_under(self.shadow, image, scale_factor, alpha);
    }
}

/// A glow: the image's outline blurred in a colour, drawn under it with no offset unless one
/// is set.
///
/// ```
/// use syrp_image::{GlowEffect, Image, ImageEffectFilter, PixelFormat};
/// use syrp_gfx_api::Colour;
/// let mut img = Image::new(PixelFormat::Argb, 12, 12, true).unwrap();
/// img.clear(syrp_geom::Rect::new(5, 5, 2, 2), Colour::WHITE);
/// GlowEffect::new(Colour::from_rgba(255, 200, 0, 255), 3.0).apply(&mut img, 1.0, 1.0);
/// assert_eq!(img.pixel_at(5, 5), Colour::WHITE);
/// assert!(img.pixel_at(3, 5).to_rgba()[3] > 0);
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlowEffect {
    shadow: DropShadow,
}

impl GlowEffect {
    /// A glow of `colour` spreading about `radius` pixels.
    ///
    /// ```
    /// let _ = syrp_image::GlowEffect::new(syrp_gfx_api::Colour::WHITE, 5.0);
    /// ```
    pub const fn new(colour: Colour, radius: f32) -> Self {
        Self {
            shadow: DropShadow::new(colour, radius, Point::new(0, 0)),
        }
    }

    /// The same glow moved by `offset`.
    ///
    /// ```
    /// let g = syrp_image::GlowEffect::new(syrp_gfx_api::Colour::WHITE, 5.0).with_offset(syrp_geom::Point::new(1, 1));
    /// let _ = g;
    /// ```
    #[must_use]
    pub const fn with_offset(mut self, offset: Point<i32>) -> Self {
        self.shadow.offset = offset;
        self
    }
}

impl ImageEffectFilter for GlowEffect {
    fn apply(&self, image: &mut Image, scale_factor: f32, alpha: f32) {
        apply_under(self.shadow, image, scale_factor, alpha);
    }
}
