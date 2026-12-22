// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Pixel formats and the pixel views that read and write one pixel's bytes.

use syrp_gfx_api::Colour;

/// How an image stores each pixel.
///
/// ```
/// use syrp_image::PixelFormat;
/// assert_eq!(PixelFormat::Argb.bytes_per_pixel(), 4);
/// assert_eq!(PixelFormat::Rgb.bytes_per_pixel(), 3);
/// assert_eq!(PixelFormat::SingleChannel.bytes_per_pixel(), 1);
/// ```
#[doc(alias = "Image::PixelFormat")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PixelFormat {
    /// Red, green, blue, alpha bytes in that order, premultiplied, as render targets store them.
    #[doc(alias = "ARGB")]
    Argb,
    /// Red, green, blue bytes. There is no alpha: every pixel is opaque.
    #[doc(alias = "RGB")]
    Rgb,
    /// One alpha byte per pixel; the colour is implied.
    SingleChannel,
}

impl PixelFormat {
    /// Bytes one pixel takes.
    ///
    /// ```
    /// assert_eq!(syrp_image::PixelFormat::Rgb.bytes_per_pixel(), 3);
    /// ```
    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Argb => 4,
            Self::Rgb => 3,
            Self::SingleChannel => 1,
        }
    }

    /// Whether the format can hold transparency.
    ///
    /// ```
    /// assert!(syrp_image::PixelFormat::Argb.has_alpha());
    /// assert!(!syrp_image::PixelFormat::Rgb.has_alpha());
    /// ```
    pub const fn has_alpha(self) -> bool {
        !matches!(self, Self::Rgb)
    }
}

pub(crate) fn premultiply(c: u8, a: u8) -> u8 {
    ((u32::from(c) * u32::from(a) + 127) / 255) as u8
}

pub(crate) fn unpremultiply(c: u8, a: u8) -> u8 {
    if a == 0 {
        return 0;
    }
    ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8
}

/// Reads one pixel of `format` from `px` (exactly `bytes_per_pixel` bytes) as a straight colour.
pub(crate) fn decode(format: PixelFormat, px: &[u8]) -> Colour {
    match format {
        PixelFormat::Argb => {
            let a = px[3];
            Colour::from_rgba(
                unpremultiply(px[0], a),
                unpremultiply(px[1], a),
                unpremultiply(px[2], a),
                a,
            )
        }
        PixelFormat::Rgb => Colour::from_rgba(px[0], px[1], px[2], 255),
        PixelFormat::SingleChannel => Colour::from_rgba(0, 0, 0, px[0]),
    }
}

/// Writes `colour` into `px`. Rgb keeps the colour composited over black, Single keeps its alpha.
pub(crate) fn encode(format: PixelFormat, colour: Colour, px: &mut [u8]) {
    let [r, g, b, a] = colour.to_rgba();
    match format {
        PixelFormat::Argb => {
            px[..4].copy_from_slice(&[premultiply(r, a), premultiply(g, a), premultiply(b, a), a]);
        }
        PixelFormat::Rgb => {
            px[..3].copy_from_slice(&[premultiply(r, a), premultiply(g, a), premultiply(b, a)]);
        }
        PixelFormat::SingleChannel => px[0] = a,
    }
}

/// A premultiplied ARGB pixel as an image stores it.
///
/// ```
/// use syrp_image::PixelArgb;
/// use syrp_gfx_api::Colour;
/// let p = PixelArgb::from_colour(Colour::from_rgba(200, 100, 50, 128));
/// assert_eq!(p.alpha(), 128);
/// assert_eq!(p.red(), 100); // premultiplied
/// assert_eq!(p.to_colour(), Colour::from_rgba(199, 100, 50, 128));
/// ```
#[doc(alias = "PixelARGB")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct PixelArgb([u8; 4]);

impl PixelArgb {
    /// From stored bytes, `[red, green, blue, alpha]`, already premultiplied.
    ///
    /// ```
    /// assert_eq!(syrp_image::PixelArgb::from_bytes([1, 2, 3, 4]).alpha(), 4);
    /// ```
    pub const fn from_bytes(bytes: [u8; 4]) -> Self {
        Self(bytes)
    }
    /// From a straight colour, premultiplying it.
    ///
    /// ```
    /// let p = syrp_image::PixelArgb::from_colour(syrp_gfx_api::Colour::WHITE);
    /// assert_eq!(p.bytes(), [255; 4]);
    /// ```
    pub fn from_colour(colour: Colour) -> Self {
        let mut px = [0; 4];
        encode(PixelFormat::Argb, colour, &mut px);
        Self(px)
    }
    /// The stored bytes, `[red, green, blue, alpha]`.
    ///
    /// ```
    /// assert_eq!(syrp_image::PixelArgb::default().bytes(), [0; 4]);
    /// ```
    pub const fn bytes(self) -> [u8; 4] {
        self.0
    }
    /// The premultiplied red byte.
    ///
    /// ```
    /// assert_eq!(syrp_image::PixelArgb::from_bytes([9, 0, 0, 255]).red(), 9);
    /// ```
    pub const fn red(self) -> u8 {
        self.0[0]
    }
    /// The premultiplied green byte.
    ///
    /// ```
    /// assert_eq!(syrp_image::PixelArgb::from_bytes([0, 9, 0, 255]).green(), 9);
    /// ```
    pub const fn green(self) -> u8 {
        self.0[1]
    }
    /// The premultiplied blue byte.
    ///
    /// ```
    /// assert_eq!(syrp_image::PixelArgb::from_bytes([0, 0, 9, 255]).blue(), 9);
    /// ```
    pub const fn blue(self) -> u8 {
        self.0[2]
    }
    /// The alpha byte.
    ///
    /// ```
    /// assert_eq!(syrp_image::PixelArgb::from_bytes([0, 0, 0, 9]).alpha(), 9);
    /// ```
    pub const fn alpha(self) -> u8 {
        self.0[3]
    }
    /// The straight colour (unpremultiplied).
    ///
    /// ```
    /// let c = syrp_gfx_api::Colour::from_rgba(10, 20, 30, 255);
    /// assert_eq!(syrp_image::PixelArgb::from_colour(c).to_colour(), c);
    /// ```
    pub fn to_colour(self) -> Colour {
        decode(PixelFormat::Argb, &self.0)
    }
}

/// An opaque RGB pixel as an image stores it.
///
/// ```
/// use syrp_image::PixelRgb;
/// use syrp_gfx_api::Colour;
/// let p = PixelRgb::from_colour(Colour::from_rgba(1, 2, 3, 255));
/// assert_eq!(p.bytes(), [1, 2, 3]);
/// assert_eq!(p.to_colour().to_rgba()[3], 255);
/// ```
#[doc(alias = "PixelRGB")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct PixelRgb([u8; 3]);

impl PixelRgb {
    /// From stored bytes, `[red, green, blue]`.
    ///
    /// ```
    /// assert_eq!(syrp_image::PixelRgb::from_bytes([1, 2, 3]).bytes(), [1, 2, 3]);
    /// ```
    pub const fn from_bytes(bytes: [u8; 3]) -> Self {
        Self(bytes)
    }
    /// From a colour; transparency is composited over black.
    ///
    /// ```
    /// let c = syrp_gfx_api::Colour::from_rgba(255, 255, 255, 128);
    /// assert_eq!(syrp_image::PixelRgb::from_colour(c).bytes(), [128; 3]);
    /// ```
    pub fn from_colour(colour: Colour) -> Self {
        let mut px = [0; 3];
        encode(PixelFormat::Rgb, colour, &mut px);
        Self(px)
    }
    /// The stored bytes, `[red, green, blue]`.
    ///
    /// ```
    /// assert_eq!(syrp_image::PixelRgb::default().bytes(), [0; 3]);
    /// ```
    pub const fn bytes(self) -> [u8; 3] {
        self.0
    }
    /// The opaque colour.
    ///
    /// ```
    /// assert_eq!(syrp_image::PixelRgb::from_bytes([0; 3]).to_colour(), syrp_gfx_api::Colour::BLACK);
    /// ```
    pub fn to_colour(self) -> Colour {
        decode(PixelFormat::Rgb, &self.0)
    }
}

/// An alpha-only pixel as an image stores it.
///
/// ```
/// use syrp_image::PixelAlpha;
/// assert_eq!(PixelAlpha::from_alpha(7).alpha(), 7);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct PixelAlpha(u8);

impl PixelAlpha {
    /// From an alpha byte.
    ///
    /// ```
    /// assert_eq!(syrp_image::PixelAlpha::from_alpha(200).alpha(), 200);
    /// ```
    pub const fn from_alpha(alpha: u8) -> Self {
        Self(alpha)
    }
    /// The alpha byte.
    ///
    /// ```
    /// assert_eq!(syrp_image::PixelAlpha::default().alpha(), 0);
    /// ```
    pub const fn alpha(self) -> u8 {
        self.0
    }
    /// The colour: black with this alpha (Syrp's choice; the format has no colour).
    ///
    /// ```
    /// let c = syrp_image::PixelAlpha::from_alpha(9).to_colour();
    /// assert_eq!(c.to_rgba(), [0, 0, 0, 9]);
    /// ```
    pub fn to_colour(self) -> Colour {
        decode(PixelFormat::SingleChannel, &[self.0])
    }
}
