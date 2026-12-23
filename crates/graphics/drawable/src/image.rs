// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`DrawableImage`].

use syrp_geom::{AffineTransform, Parallelogram, Rect, RectanglePlacement};
use syrp_gfx::{ColourExt, Graphics, PathExt};
use syrp_gfx_api::{Colour, ImageHandle, Path, ResamplingQuality};
use syrp_image::Image;

/// A bitmap image, drawn into a parallelogram.
///
/// A display list names images by handle. This one uses the handle that an
/// [`ImageRegistry`](syrp_image::ImageRegistry) gives the same image, so a renderer that looks
/// handles up there finds it once
/// [`Drawable::register_images`](crate::Drawable::register_images) has been called.
/// ```
/// use syrp_drawable::DrawableImage;
/// use syrp_geom::Rect;
/// use syrp_image::{Image, PixelFormat};
/// let image = Image::new(PixelFormat::Argb, 8, 4, true)?;
/// let drawable = DrawableImage::new(image);
/// assert_eq!(drawable.bounding_box().bounding_box(), Rect::new(0.0, 0.0, 8.0, 4.0));
/// # Ok::<(), syrp_image::ImageError>(())
/// ```
#[derive(Clone, Debug)]
pub struct DrawableImage {
    image: Image,
    opacity: f32,
    overlay: Colour,
    target: Option<Parallelogram<f32>>,
    quality: ResamplingQuality,
}

impl DrawableImage {
    /// Draws `image` at its own size with its top left corner at (0, 0). A null image draws
    /// nothing.
    /// ```
    /// use syrp_drawable::DrawableImage;
    /// assert!(DrawableImage::new(syrp_image::Image::null()).image().is_null());
    /// ```
    pub fn new(image: Image) -> Self {
        Self {
            image,
            opacity: 1.0,
            overlay: Colour::TRANSPARENT,
            target: None,
            quality: ResamplingQuality::High,
        }
    }

    /// The image.
    /// ```
    /// use syrp_drawable::DrawableImage;
    /// assert_eq!(DrawableImage::new(syrp_image::Image::null()).image().width(), 0);
    /// ```
    #[doc(alias = "getImage")]
    pub fn image(&self) -> &Image {
        &self.image
    }

    /// Changes the image. A bounding box that was set stays; otherwise the new image is drawn at
    /// its own size.
    /// ```
    /// use syrp_drawable::DrawableImage;
    /// use syrp_image::{Image, PixelFormat};
    /// let mut drawable = DrawableImage::new(Image::null());
    /// drawable.set_image(Image::new(PixelFormat::Rgb, 2, 2, true)?);
    /// assert_eq!(drawable.bounding_box().width(), 2.0);
    /// # Ok::<(), syrp_image::ImageError>(())
    /// ```
    #[doc(alias = "setImage")]
    pub fn set_image(&mut self, image: Image) {
        self.image = image;
    }

    /// The opacity of the image and its overlay together, 0 to 1.
    /// ```
    /// use syrp_drawable::DrawableImage;
    /// assert_eq!(DrawableImage::new(syrp_image::Image::null()).opacity(), 1.0);
    /// ```
    #[doc(alias = "getOpacity")]
    pub fn opacity(&self) -> f32 {
        self.opacity
    }

    /// Sets the opacity (clamped to 0 to 1; NaN is 0). It multiplies with the opacity of the
    /// [`Drawable`](crate::Drawable) that holds this image.
    /// ```
    /// use syrp_drawable::DrawableImage;
    /// let faint = DrawableImage::new(syrp_image::Image::null()).with_opacity(0.25);
    /// assert_eq!(faint.opacity(), 0.25);
    /// ```
    #[doc(alias = "setOpacity")]
    #[must_use]
    pub fn with_opacity(mut self, opacity: f32) -> Self {
        self.opacity = crate::tree::unit(opacity);
        self
    }

    /// The colour laid over the image; transparent at first.
    /// ```
    /// use syrp_drawable::DrawableImage;
    /// let drawable = DrawableImage::new(syrp_image::Image::null());
    /// assert_eq!(drawable.overlay_colour(), syrp_gfx_api::Colour::TRANSPARENT);
    /// ```
    #[doc(alias = "getOverlayColour")]
    pub fn overlay_colour(&self) -> Colour {
        self.overlay
    }

    /// Lays `colour` over the image, with the image's alpha channel as a mask. A half
    /// transparent black darkens the image, for example.
    /// ```
    /// use syrp_drawable::DrawableImage;
    /// use syrp_gfx::{ColourExt, colours};
    /// let shade = colours::BLACK.with_alpha(0.5);
    /// let dark = DrawableImage::new(syrp_image::Image::null()).with_overlay_colour(shade);
    /// assert_eq!(dark.overlay_colour(), shade);
    /// ```
    #[doc(alias = "setOverlayColour")]
    #[must_use]
    pub fn with_overlay_colour(mut self, colour: Colour) -> Self {
        self.overlay = colour;
        self
    }

    /// Where the image is drawn: its corners go to those of this parallelogram.
    /// ```
    /// use syrp_drawable::DrawableImage;
    /// let nothing = DrawableImage::new(syrp_image::Image::null());
    /// assert_eq!(nothing.bounding_box().width(), 0.0);
    /// ```
    #[doc(alias = "getBoundingBox")]
    pub fn bounding_box(&self) -> Parallelogram<f32> {
        self.target.unwrap_or_else(|| self.source().into())
    }

    /// Draws the image into `target`, a parallelogram or a `Rect`, stretching it to fit.
    /// ```
    /// use syrp_drawable::DrawableImage;
    /// use syrp_geom::Rect;
    /// let area = Rect::new(5.0, 5.0, 20.0, 10.0);
    /// let drawable = DrawableImage::new(syrp_image::Image::null()).with_bounding_box(area);
    /// assert_eq!(drawable.bounding_box().bounding_box(), area);
    /// ```
    #[doc(alias = "setBoundingBox")]
    #[must_use]
    pub fn with_bounding_box(mut self, target: impl Into<Parallelogram<f32>>) -> Self {
        self.target = Some(target.into());
        self
    }

    /// How pixels are interpolated; `High` at first.
    /// ```
    /// use syrp_drawable::DrawableImage;
    /// use syrp_gfx_api::ResamplingQuality;
    /// let drawable = DrawableImage::new(syrp_image::Image::null());
    /// assert_eq!(drawable.resampling_quality(), ResamplingQuality::High);
    /// ```
    pub fn resampling_quality(&self) -> ResamplingQuality {
        self.quality
    }

    /// Sets how pixels are interpolated.
    /// ```
    /// use syrp_drawable::DrawableImage;
    /// use syrp_gfx_api::ResamplingQuality;
    /// let pixel_art = DrawableImage::new(syrp_image::Image::null())
    ///     .with_resampling_quality(ResamplingQuality::Low);
    /// assert_eq!(pixel_art.resampling_quality(), ResamplingQuality::Low);
    /// ```
    #[doc(alias = "setImageResamplingQuality")]
    #[must_use]
    pub fn with_resampling_quality(mut self, quality: ResamplingQuality) -> Self {
        self.quality = quality;
        self
    }

    fn source(&self) -> Rect<f32> {
        self.image.bounds().cast()
    }

    /// The four sides of the drawn area, or an empty path for a null image.
    pub(crate) fn outline(&self) -> Path {
        let mut path = Path::new();
        if !self.image.is_null() {
            let b = self.bounding_box();
            path.add_quadrilateral(b.top_left, b.top_right, b.bottom_right(), b.bottom_left);
        }
        path
    }

    pub(crate) fn draw(&self, g: &mut Graphics<'_>, opacity: f32) {
        let Some(id) = self.image.data_id() else {
            return;
        };
        let (handle, source) = (ImageHandle::from_raw(id), self.source());
        let opacity = opacity * self.opacity;
        let has_overlay = !self.overlay.is_transparent();
        // The overlay must not show the image through twice, so both go into one layer.
        let layer = has_overlay && opacity < 1.0;
        if layer {
            g.begin_transparency_layer(opacity);
        }
        g.add_transform(&onto(source, &self.bounding_box()));
        g.set_opacity(if layer { 1.0 } else { opacity });
        g.draw_image(
            handle,
            source,
            RectanglePlacement::STRETCH_TO_FIT,
            self.quality,
        );
        if has_overlay {
            g.reduce_clip_region_to_image(handle, &AffineTransform::IDENTITY);
            g.set_colour(self.overlay);
            g.fill_rect(source);
        }
        if layer {
            // The layer begun above is the last state saved.
            let _ = g.end_transparency_layer();
        }
    }
}

/// The transform that moves the corners of `from` to those of `to`. One without an area cannot
/// be stretched, so it stays where it is.
pub(crate) fn onto(from: Rect<f32>, to: &Parallelogram<f32>) -> AffineTransform {
    if from.is_empty() || Parallelogram::from(from) == *to {
        return AffineTransform::IDENTITY;
    }
    let from: Rect<f64> = from.cast();
    let [o, x, y] = [to.top_left, to.top_right, to.bottom_left].map(|p| p.cast::<f64>());
    let (w, h) = (from.width(), from.height());
    AffineTransform::translation(-from.x(), -from.y()).followed_by(&AffineTransform::new(
        (x.x - o.x) / w,
        (y.x - o.x) / h,
        o.x,
        (x.y - o.y) / w,
        (y.y - o.y) / h,
        o.y,
    ))
}
