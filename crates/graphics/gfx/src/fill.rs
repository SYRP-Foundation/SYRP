// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`FillType`]: what a shape is filled with.

use syrp_geom::AffineTransform;
use syrp_gfx_api::{Brush, Colour, ImageHandle};

use crate::{ColourExt, ColourGradient};

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Colour(Colour),
    Gradient(ColourGradient),
    Tiled {
        image: ImageHandle,
        transform: AffineTransform,
        size: Option<(f32, f32)>,
    },
}

/// A solid colour, a gradient or a tiled image, with an overall opacity in `0..=1`.
/// ```
/// use syrp_gfx::{colours, FillType};
/// let f = FillType::from_colour(colours::RED).with_opacity(0.5);
/// assert!(f.is_colour() && !f.is_invisible());
/// assert_eq!(f.opacity(), 0.5);
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct FillType {
    kind: Kind,
    opacity: f32,
}

impl FillType {
    /// A solid colour fill with opacity 1.
    /// ```
    /// assert!(syrp_gfx::FillType::from_colour(syrp_gfx::colours::RED).is_colour());
    /// ```
    pub fn from_colour(colour: Colour) -> Self {
        FillType {
            kind: Kind::Colour(colour),
            opacity: 1.0,
        }
    }

    /// A gradient fill with opacity 1.
    /// ```
    /// use syrp_gfx::{colours, ColourGradient, FillType};
    /// let g = ColourGradient::vertical(colours::RED, 0.0, colours::BLUE, 1.0);
    /// assert!(FillType::from_gradient(g).is_gradient());
    /// ```
    pub fn from_gradient(gradient: ColourGradient) -> Self {
        FillType {
            kind: Kind::Gradient(gradient),
            opacity: 1.0,
        }
    }

    /// A tiled image fill: the image placed by `transform`, repeated, with opacity 1. To draw
    /// with it, `Graphics` also needs its [size](FillType::with_tile_size).
    /// ```
    /// use syrp_geom::AffineTransform;
    /// use syrp_gfx::FillType;
    /// use syrp_gfx_api::ImageHandle;
    /// let f = FillType::from_tiled_image(ImageHandle::from_raw(1), AffineTransform::IDENTITY);
    /// assert!(f.is_tiled_image());
    /// ```
    pub fn from_tiled_image(image: ImageHandle, transform: AffineTransform) -> Self {
        FillType {
            kind: Kind::Tiled {
                image,
                transform,
                size: None,
            },
            opacity: 1.0,
        }
    }

    /// True for a solid colour fill.
    /// ```
    /// assert!(syrp_gfx::FillType::from_colour(syrp_gfx::colours::RED).is_colour());
    /// ```
    #[doc(alias = "isColour")]
    pub fn is_colour(&self) -> bool {
        matches!(self.kind, Kind::Colour(_))
    }

    /// True for a gradient fill.
    /// ```
    /// assert!(!syrp_gfx::FillType::from_colour(syrp_gfx::colours::RED).is_gradient());
    /// ```
    #[doc(alias = "isGradient")]
    pub fn is_gradient(&self) -> bool {
        matches!(self.kind, Kind::Gradient(_))
    }

    /// True for a tiled image fill.
    /// ```
    /// assert!(!syrp_gfx::FillType::from_colour(syrp_gfx::colours::RED).is_tiled_image());
    /// ```
    #[doc(alias = "isTiledImage")]
    pub fn is_tiled_image(&self) -> bool {
        matches!(self.kind, Kind::Tiled { .. })
    }

    /// The solid colour, if this is a colour fill (before the overall opacity).
    /// ```
    /// use syrp_gfx::{colours, FillType};
    /// assert_eq!(FillType::from_colour(colours::RED).colour(), Some(colours::RED));
    /// ```
    pub fn colour(&self) -> Option<Colour> {
        match self.kind {
            Kind::Colour(c) => Some(c),
            _ => None,
        }
    }

    /// The gradient, if this is a gradient fill.
    /// ```
    /// use syrp_gfx::{colours, FillType};
    /// assert!(FillType::from_colour(colours::RED).gradient().is_none());
    /// ```
    pub fn gradient(&self) -> Option<&ColourGradient> {
        match &self.kind {
            Kind::Gradient(g) => Some(g),
            _ => None,
        }
    }

    /// The image and its placement, if this is a tiled image fill.
    /// ```
    /// use syrp_geom::AffineTransform;
    /// use syrp_gfx::FillType;
    /// use syrp_gfx_api::ImageHandle;
    /// let f = FillType::from_tiled_image(ImageHandle::from_raw(3), AffineTransform::IDENTITY);
    /// assert_eq!(f.tiled_image().unwrap().0, ImageHandle::from_raw(3));
    /// ```
    pub fn tiled_image(&self) -> Option<(ImageHandle, AffineTransform)> {
        match self.kind {
            Kind::Tiled {
                image, transform, ..
            } => Some((image, transform)),
            _ => None,
        }
    }

    /// The same fill with the size of one tile, before its transform: usually the image's width
    /// and height. An [`ImageHandle`] does not carry a size, so `Graphics` needs this to place
    /// the copies. Sizes that are not positive and finite are ignored, as is any on a fill that
    /// is not a tiled image.
    /// ```
    /// use syrp_geom::AffineTransform;
    /// use syrp_gfx::FillType;
    /// use syrp_gfx_api::ImageHandle;
    /// let f = FillType::from_tiled_image(ImageHandle::from_raw(3), AffineTransform::IDENTITY);
    /// assert_eq!(f.with_tile_size(32.0, 16.0).tile_size(), Some((32.0, 16.0)));
    /// ```
    #[must_use]
    pub fn with_tile_size(mut self, width: f32, height: f32) -> Self {
        let usable = |v: f32| v > 0.0 && v.is_finite();
        if let Kind::Tiled { size, .. } = &mut self.kind
            && usable(width)
            && usable(height)
        {
            *size = Some((width, height));
        }
        self
    }

    /// The size of one tile, if this is a tiled image fill that was given one.
    /// ```
    /// use syrp_gfx::{FillType, colours};
    /// assert_eq!(FillType::from_colour(colours::RED).tile_size(), None);
    /// ```
    pub fn tile_size(&self) -> Option<(f32, f32)> {
        match self.kind {
            Kind::Tiled { size, .. } => size,
            _ => None,
        }
    }

    /// The overall opacity, `0..=1`.
    /// ```
    /// assert_eq!(syrp_gfx::FillType::from_colour(syrp_gfx::colours::RED).opacity(), 1.0);
    /// ```
    #[doc(alias = "getOpacity")]
    pub fn opacity(&self) -> f32 {
        self.opacity
    }

    /// The fill with a new overall opacity (clamped to `0..=1`, NaN is 0). It replaces the old
    /// opacity; it does not multiply.
    /// ```
    /// use syrp_gfx::{colours, FillType};
    /// let f = FillType::from_colour(colours::RED).with_opacity(0.5).with_opacity(2.0);
    /// assert_eq!(f.opacity(), 1.0);
    /// ```
    #[doc(alias = "setOpacity")]
    pub fn with_opacity(mut self, opacity: f32) -> Self {
        self.opacity = if opacity.is_nan() {
            0.0
        } else {
            opacity.clamp(0.0, 1.0)
        };
        self
    }

    /// True when nothing would be drawn: opacity 0, a fully transparent colour or a fully
    /// transparent gradient. A tiled image is invisible only at opacity 0, because its pixels
    /// are not known here.
    /// ```
    /// use syrp_gfx::{colours, FillType};
    /// assert!(FillType::from_colour(colours::TRANSPARENT_BLACK).is_invisible());
    /// assert!(FillType::from_colour(colours::RED).with_opacity(0.0).is_invisible());
    /// ```
    #[doc(alias = "isInvisible")]
    pub fn is_invisible(&self) -> bool {
        self.opacity <= 0.0
            || match &self.kind {
                Kind::Colour(c) => c.is_transparent(),
                Kind::Gradient(g) => g.is_invisible(),
                Kind::Tiled { .. } => false,
            }
    }

    /// The fill moved by `transform`: a gradient's points and a tiled image's placement move; a
    /// solid colour is unchanged.
    /// ```
    /// use syrp_geom::AffineTransform;
    /// use syrp_gfx::{colours, FillType};
    /// let f = FillType::from_colour(colours::RED);
    /// assert_eq!(f.clone().transformed(&AffineTransform::translation(3.0, 3.0)), f);
    /// ```
    pub fn transformed(self, transform: &AffineTransform) -> Self {
        let kind = match self.kind {
            Kind::Colour(c) => Kind::Colour(c),
            Kind::Gradient(g) => Kind::Gradient(g.with_transform(transform)),
            Kind::Tiled {
                image,
                transform: t,
                size,
            } => Kind::Tiled {
                image,
                size,
                transform: t.followed_by(transform),
            },
        };
        FillType {
            kind,
            opacity: self.opacity,
        }
    }

    /// The contract [`Brush`] for colour and gradient fills, with the overall opacity applied to
    /// the alpha. A tiled image has no `Brush` form in the frozen contract, so this is `None`;
    /// draw it as a clip plus `draw_image`.
    /// ```
    /// use syrp_geom::AffineTransform;
    /// use syrp_gfx::{colours, FillType};
    /// use syrp_gfx_api::ImageHandle;
    /// assert!(FillType::from_colour(colours::RED).as_brush().is_some());
    /// let tiled = FillType::from_tiled_image(ImageHandle::from_raw(1), AffineTransform::IDENTITY);
    /// assert!(tiled.as_brush().is_none());
    /// ```
    pub fn as_brush(&self) -> Option<Brush> {
        match &self.kind {
            Kind::Colour(c) => Some(Brush::solid(c.with_multiplied_alpha(self.opacity))),
            Kind::Gradient(g) => {
                let mut g = g.clone();
                g.multiply_opacity(self.opacity);
                Some(g.to_brush())
            }
            Kind::Tiled { .. } => None,
        }
    }
}
