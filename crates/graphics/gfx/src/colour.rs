// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ColourExt`]: the behaviour of JUCE's `Colour` on [`syrp_gfx_api::Colour`].
//!
//! The public documentation fixes ranges and the headline behaviour but not the arithmetic
//! behind HSB conversion, `brighter`, `darker`, the contrast helpers or rounding. Where the
//! documentation is silent the choice is Syrp's, written in the method's rustdoc and pinned by a
//! test whose name ends in `_syrp_choice`; the crate `AGENTS.md` lists them under "Open
//! questions". All float inputs are clamped to their documented range and NaN counts as 0.

use std::fmt;

use syrp_error::{Diagnostic, ErrorCode};
use syrp_gfx_api::Colour;

use crate::colours;

/// Errors from the strict colour-string parser, catalogued in `errors/gfx.toml`.
/// ```
/// use syrp_error::Diagnostic;
/// use syrp_gfx::{ColourError, ColourExt};
/// let e = syrp_gfx_api::Colour::from_string("fff").unwrap_err();
/// assert_eq!(e, ColourError::BadLength(3));
/// assert_eq!(e.code().as_str(), "SYRP-GFX-0100");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ColourError {
    /// The text is not exactly eight characters long (`SYRP-GFX-0100`); holds its length.
    BadLength(usize),
    /// The text has a character that is not a hexadecimal digit (`SYRP-GFX-0101`).
    BadDigit,
}

impl fmt::Display for ColourError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadLength(n) => write!(f, "colour text has {n} characters, expected 8"),
            Self::BadDigit => f.write_str("colour text has a non-hexadecimal character"),
        }
    }
}

impl std::error::Error for ColourError {}

impl Diagnostic for ColourError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::BadLength(_) => "SYRP-GFX-0100",
            Self::BadDigit => "SYRP-GFX-0101",
        })
    }
}

fn unit(v: f32) -> f32 {
    if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) }
}

fn byte(v: f32) -> u8 {
    (unit(v) * 255.0).round() as u8
}

fn f(b: u8) -> f32 {
    f32::from(b) / 255.0
}

/// Hue, saturation and value (HSB) from RGB bytes, all in `0..=1`.
fn hsb_of([r, g, b]: [u8; 3]) -> (f32, f32, f32) {
    let (r, g, b) = (f(r), f(g), f(b));
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    let s = if max > 0.0 { d / max } else { 0.0 };
    (hue_of(r, g, b, max, d), s, max)
}

fn hue_of(r: f32, g: f32, b: f32, max: f32, d: f32) -> f32 {
    if d <= 0.0 {
        return 0.0;
    }
    let h = if max == r {
        (g - b) / d
    } else if max == g {
        2.0 + (b - r) / d
    } else {
        4.0 + (r - g) / d
    };
    (h / 6.0).rem_euclid(1.0)
}

fn rgb_from_hsv(h: f32, s: f32, v: f32) -> [u8; 3] {
    let h = unit(h) * 6.0;
    let (s, v) = (unit(s), unit(v));
    let i = h.floor().min(5.0);
    let fr = h - i;
    let (p, q, t) = (
        v * (1.0 - s),
        v * (1.0 - s * fr),
        v * (1.0 - s * (1.0 - fr)),
    );
    let (r, g, b) = match i as u8 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    [byte(r), byte(g), byte(b)]
}

fn hsl_of(rgb: [u8; 3]) -> (f32, f32, f32) {
    let (h, _, _) = hsb_of(rgb);
    let [r, g, b] = rgb.map(f);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    let s = if d <= 0.0 {
        0.0
    } else {
        d / (1.0 - (2.0 * l - 1.0).abs())
    };
    (h, unit(s), l)
}

fn rgb_from_hsl(h: f32, s: f32, l: f32) -> [u8; 3] {
    let (s, l) = (unit(s), unit(l));
    let v = l + s * l.min(1.0 - l);
    let sv = if v <= 0.0 { 0.0 } else { 2.0 * (1.0 - l / v) };
    rgb_from_hsv(h, sv, v)
}

fn lerp8(a: u8, b: u8, p: f32) -> u8 {
    (f32::from(a) + (f32::from(b) - f32::from(a)) * p)
        .round()
        .clamp(0.0, 255.0) as u8
}

/// The behaviour of JUCE's `Colour`, as an extension trait on [`syrp_gfx_api::Colour`] (the
/// contract owns the storage: straight-alpha ARGB8). Import the trait to use the methods.
///
/// Hue, saturation, brightness, lightness and alpha floats are in `0..=1`; hue wraps in
/// [`with_rotated_hue`](ColourExt::with_rotated_hue) and is clamped elsewhere, as the
/// documentation says "clipped".
/// ```
/// use syrp_gfx::ColourExt;
/// use syrp_gfx_api::Colour;
/// let c = Colour::from_hsb(0.0, 1.0, 1.0, 1.0);
/// assert_eq!(c.argb(), 0xffff_0000);
/// assert_eq!(c.brighter(0.0), c);
/// ```
#[doc(alias = "Colour")]
pub trait ColourExt: Sized + Copy {
    /// An opaque colour from 8-bit channels.
    /// ```
    /// use syrp_gfx::ColourExt;
    /// assert_eq!(syrp_gfx_api::Colour::from_rgb(1, 2, 3).argb(), 0xff01_0203);
    /// ```
    #[doc(alias = "fromRGB")]
    fn from_rgb(r: u8, g: u8, b: u8) -> Self;
    /// From 8-bit channels and a float alpha, clamped to `0..=1`.
    /// ```
    /// use syrp_gfx::ColourExt;
    /// assert_eq!(syrp_gfx_api::Colour::from_rgb_float_alpha(1, 2, 3, 0.5).argb(), 0x8001_0203);
    /// ```
    fn from_rgb_float_alpha(r: u8, g: u8, b: u8, alpha: f32) -> Self;
    /// From float channels, each clamped to `0..=1`.
    /// ```
    /// use syrp_gfx::ColourExt;
    /// assert_eq!(syrp_gfx_api::Colour::from_float_rgba(1.0, 0.0, 2.0, 1.0).argb(), 0xffff_00ff);
    /// ```
    #[doc(alias = "fromFloatRGBA")]
    fn from_float_rgba(r: f32, g: f32, b: f32, alpha: f32) -> Self;
    /// From hue, saturation, brightness (HSV) and a float alpha.
    /// ```
    /// use syrp_gfx::ColourExt;
    /// assert_eq!(syrp_gfx_api::Colour::from_hsb(1.0 / 3.0, 1.0, 1.0, 1.0).argb(), 0xff00_ff00);
    /// ```
    #[doc(alias = "fromHSV")]
    fn from_hsb(hue: f32, saturation: f32, brightness: f32, alpha: f32) -> Self;
    /// From hue, saturation, lightness (HSL) and a float alpha.
    /// ```
    /// use syrp_gfx::ColourExt;
    /// assert_eq!(syrp_gfx_api::Colour::from_hsl(0.0, 1.0, 0.5, 1.0).argb(), 0xffff_0000);
    /// ```
    #[doc(alias = "fromHSL")]
    fn from_hsl(hue: f32, saturation: f32, lightness: f32, alpha: f32) -> Self;
    /// An opaque grey, `0.0` black to `1.0` white.
    /// ```
    /// use syrp_gfx::ColourExt;
    /// assert_eq!(syrp_gfx_api::Colour::grey_level(1.0).argb(), 0xffff_ffff);
    /// ```
    #[doc(alias = "greyLevel")]
    fn grey_level(level: f32) -> Self;

    /// Red, `0..=255`.
    /// ```
    /// use syrp_gfx::ColourExt;
    /// assert_eq!(syrp_gfx_api::Colour::from_argb(0xff01_0203).red(), 1);
    /// ```
    #[doc(alias = "getRed")]
    fn red(self) -> u8;
    /// Green, `0..=255`.
    /// ```
    /// use syrp_gfx::ColourExt;
    /// assert_eq!(syrp_gfx_api::Colour::from_argb(0xff01_0203).green(), 2);
    /// ```
    #[doc(alias = "getGreen")]
    fn green(self) -> u8;
    /// Blue, `0..=255`.
    /// ```
    /// use syrp_gfx::ColourExt;
    /// assert_eq!(syrp_gfx_api::Colour::from_argb(0xff01_0203).blue(), 3);
    /// ```
    #[doc(alias = "getBlue")]
    fn blue(self) -> u8;
    /// Alpha, `0..=255`.
    /// ```
    /// use syrp_gfx::ColourExt;
    /// assert_eq!(syrp_gfx_api::Colour::from_argb(0x8001_0203).alpha(), 0x80);
    /// ```
    #[doc(alias = "getAlpha")]
    fn alpha(self) -> u8;
    /// Red as a float in `0..=1`.
    /// ```
    /// use syrp_gfx::ColourExt;
    /// assert_eq!(syrp_gfx_api::Colour::WHITE.float_red(), 1.0);
    /// ```
    #[doc(alias = "getFloatRed")]
    fn float_red(self) -> f32;
    /// Green as a float in `0..=1`.
    /// ```
    /// use syrp_gfx::ColourExt;
    /// assert_eq!(syrp_gfx_api::Colour::BLACK.float_green(), 0.0);
    /// ```
    #[doc(alias = "getFloatGreen")]
    fn float_green(self) -> f32;
    /// Blue as a float in `0..=1`.
    /// ```
    /// use syrp_gfx::ColourExt;
    /// assert_eq!(syrp_gfx_api::Colour::WHITE.float_blue(), 1.0);
    /// ```
    #[doc(alias = "getFloatBlue")]
    fn float_blue(self) -> f32;
    /// Alpha as a float in `0..=1`.
    /// ```
    /// use syrp_gfx::ColourExt;
    /// assert_eq!(syrp_gfx_api::Colour::TRANSPARENT.float_alpha(), 0.0);
    /// ```
    #[doc(alias = "getFloatAlpha")]
    fn float_alpha(self) -> f32;
    /// True when alpha is 255.
    /// ```
    /// use syrp_gfx::ColourExt;
    /// assert!(syrp_gfx_api::Colour::BLACK.is_opaque());
    /// ```
    #[doc(alias = "isOpaque")]
    fn is_opaque(self) -> bool;
    /// True when alpha is 0.
    /// ```
    /// use syrp_gfx::ColourExt;
    /// assert!(syrp_gfx_api::Colour::TRANSPARENT.is_transparent());
    /// ```
    #[doc(alias = "isTransparent")]
    fn is_transparent(self) -> bool;

    /// Hue in `0..=1` (0 for greys).
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// assert!((colours::LIME.hue() - 1.0 / 3.0).abs() < 1e-6);
    /// ```
    #[doc(alias = "getHue")]
    fn hue(self) -> f32;
    /// HSB saturation in `0..=1`.
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// assert_eq!(colours::RED.saturation(), 1.0);
    /// ```
    #[doc(alias = "getSaturation")]
    fn saturation(self) -> f32;
    /// HSL saturation in `0..=1`.
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// assert_eq!(colours::WHITE.saturation_hsl(), 0.0);
    /// ```
    #[doc(alias = "getSaturationHSL")]
    fn saturation_hsl(self) -> f32;
    /// HSB brightness (the largest channel) in `0..=1`.
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// assert_eq!(colours::BLUE.brightness(), 1.0);
    /// ```
    #[doc(alias = "getBrightness")]
    fn brightness(self) -> f32;
    /// HSL lightness in `0..=1`.
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// assert_eq!(colours::RED.lightness(), 0.5);
    /// ```
    #[doc(alias = "getLightness")]
    fn lightness(self) -> f32;
    /// Perceived brightness in `0..=1`. Syrp's choice: the weighted sum
    /// `0.299 r + 0.587 g + 0.114 b` of the float channels, so green counts most.
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// assert!(colours::LIME.perceived_brightness() > colours::BLUE.perceived_brightness());
    /// ```
    #[doc(alias = "getPerceivedBrightness")]
    fn perceived_brightness(self) -> f32;
    /// Hue, saturation and brightness at once.
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// assert_eq!(colours::WHITE.hsb(), (0.0, 0.0, 1.0));
    /// ```
    #[doc(alias = "getHSB")]
    fn hsb(self) -> (f32, f32, f32);
    /// Hue, saturation and lightness at once.
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// assert_eq!(colours::BLACK.hsl(), (0.0, 0.0, 0.0));
    /// ```
    #[doc(alias = "getHSL")]
    fn hsl(self) -> (f32, f32, f32);

    /// The same colour with a float alpha (clamped to `0..=1`).
    /// ```
    /// use syrp_gfx::ColourExt;
    /// assert_eq!(syrp_gfx_api::Colour::WHITE.with_alpha(0.0).argb(), 0x00ff_ffff);
    /// ```
    #[doc(alias = "withAlpha")]
    fn with_alpha(self, alpha: f32) -> Self;
    /// The same colour with an 8-bit alpha.
    /// ```
    /// use syrp_gfx::ColourExt;
    /// assert_eq!(syrp_gfx_api::Colour::WHITE.with_alpha_u8(0x40).argb(), 0x40ff_ffff);
    /// ```
    fn with_alpha_u8(self, alpha: u8) -> Self;
    /// Alpha multiplied by `multiplier` (result clamped).
    /// ```
    /// use syrp_gfx::ColourExt;
    /// assert_eq!(syrp_gfx_api::Colour::WHITE.with_multiplied_alpha(0.5).alpha(), 128);
    /// ```
    #[doc(alias = "withMultipliedAlpha")]
    fn with_multiplied_alpha(self, multiplier: f32) -> Self;
    /// A different hue (clamped to `0..=1`), keeping saturation, brightness and alpha.
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// assert_eq!(colours::RED.with_hue(1.0 / 3.0), colours::LIME);
    /// ```
    #[doc(alias = "withHue")]
    fn with_hue(self, hue: f32) -> Self;
    /// A different HSB saturation.
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// assert_eq!(colours::RED.with_saturation(0.0), colours::WHITE);
    /// ```
    #[doc(alias = "withSaturation")]
    fn with_saturation(self, saturation: f32) -> Self;
    /// A different HSL saturation.
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// assert_eq!(colours::RED.with_saturation_hsl(0.0), colours::GREY.with_lightness(0.5));
    /// ```
    #[doc(alias = "withSaturationHSL")]
    fn with_saturation_hsl(self, saturation: f32) -> Self;
    /// A different HSB brightness.
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// assert_eq!(colours::RED.with_brightness(0.0), colours::BLACK);
    /// ```
    #[doc(alias = "withBrightness")]
    fn with_brightness(self, brightness: f32) -> Self;
    /// A different HSL lightness.
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// assert_eq!(colours::RED.with_lightness(1.0), colours::WHITE);
    /// ```
    #[doc(alias = "withLightness")]
    fn with_lightness(self, lightness: f32) -> Self;
    /// The hue moved by `amount` and wrapped into `0..1`.
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// assert_eq!(colours::RED.with_rotated_hue(1.0), colours::RED);
    /// ```
    #[doc(alias = "withRotatedHue")]
    fn with_rotated_hue(self, amount: f32) -> Self;
    /// HSB saturation times `multiplier` (clamped).
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// assert_eq!(colours::RED.with_multiplied_saturation(0.0), colours::WHITE);
    /// ```
    #[doc(alias = "withMultipliedSaturation")]
    fn with_multiplied_saturation(self, multiplier: f32) -> Self;
    /// HSB brightness times `multiplier` (clamped).
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// assert_eq!(colours::RED.with_multiplied_brightness(0.0), colours::BLACK);
    /// ```
    #[doc(alias = "withMultipliedBrightness")]
    fn with_multiplied_brightness(self, multiplier: f32) -> Self;

    /// A brighter colour; `0` leaves it unchanged, larger is brighter (negative is treated as
    /// 0). The documented default amount is `0.4`. Syrp's choice: the HSB brightness `b`
    /// becomes `1 - (1 - b) / (1 + amount)`.
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// assert!(colours::GREY.brighter(0.4).brightness() > colours::GREY.brightness());
    /// ```
    fn brighter(self, amount: f32) -> Self;
    /// A darker colour; `0` leaves it unchanged. The documented default amount is `0.4`.
    /// Syrp's choice: the HSB brightness becomes `b / (1 + amount)`.
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// assert!(colours::GREY.darker(0.4).brightness() < colours::GREY.brightness());
    /// ```
    fn darker(self, amount: f32) -> Self;
    /// A colour clearly visible against this one: black or white (whichever is further in
    /// perceived brightness), blended in by `amount` (documented default `1.0`), keeping this
    /// colour's alpha. Black with `1.0` gives white and white with `1.0` gives black.
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// assert_eq!(colours::BLACK.contrasting(1.0), colours::WHITE);
    /// assert_eq!(colours::WHITE.contrasting(1.0), colours::BLACK);
    /// ```
    fn contrasting(self, amount: f32) -> Self;
    /// `target` with its luminosity nudged, towards white or black, until its perceived
    /// brightness differs from this colour's by at least `min_contrast` (or as far as it can
    /// go). Keeps `target`'s alpha.
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// let c = colours::BLACK.contrasting_with(colours::GREY, 0.8);
    /// assert!(c.perceived_brightness() - colours::BLACK.perceived_brightness() >= 0.79);
    /// ```
    fn contrasting_with(self, target: Self, min_contrast: f32) -> Self;
    /// A colour that contrasts with both `a` and `b`. Syrp's choice: of black, mid grey and
    /// white, the one whose perceived brightness is furthest from the nearer of the two.
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// use syrp_gfx_api::Colour;
    /// assert_eq!(Colour::contrasting_both(colours::BLACK, colours::GREY), colours::WHITE);
    /// ```
    fn contrasting_both(a: Self, b: Self) -> Self;
    /// This colour blended towards `other` by `proportion` of `other` (clamped to `0..=1`), per
    /// channel including alpha, rounded to nearest.
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// assert_eq!(colours::BLACK.interpolated_with(colours::WHITE, 0.5).argb(), 0xff80_8080);
    /// ```
    #[doc(alias = "interpolatedWith")]
    fn interpolated_with(self, other: Self, proportion: f32) -> Self;
    /// This colour with `foreground` alpha-composited over it (straight alpha, source-over).
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// assert_eq!(colours::WHITE.overlaid_with(colours::RED.with_alpha(0.0)), colours::WHITE);
    /// assert_eq!(colours::WHITE.overlaid_with(colours::RED), colours::RED);
    /// ```
    #[doc(alias = "overlaidWith")]
    fn overlaid_with(self, foreground: Self) -> Self;
    /// The grey of equal perceived brightness, keeping alpha.
    /// ```
    /// use syrp_gfx::{colours, ColourExt};
    /// assert_eq!(colours::WHITE.greyscale(), colours::WHITE);
    /// ```
    fn greyscale(self) -> Self;

    /// The eight lowercase hex digits `aarrggbb`; [`from_string`](ColourExt::from_string) reads
    /// them back. (Named `to_string_hex` so it does not clash with `ToString`.)
    /// ```
    /// use syrp_gfx::ColourExt;
    /// assert_eq!(syrp_gfx_api::Colour::from_argb(0x8001_0203).to_string_hex(), "80010203");
    /// ```
    #[doc(alias = "toString")]
    fn to_string_hex(self) -> String;
    /// `RRGGBB`, or `AARRGGBB` with `include_alpha`, in upper case.
    /// ```
    /// use syrp_gfx::ColourExt;
    /// let c = syrp_gfx_api::Colour::from_argb(0x80ab_cdef);
    /// assert_eq!(c.to_display_string(false), "ABCDEF");
    /// assert_eq!(c.to_display_string(true), "80ABCDEF");
    /// ```
    #[doc(alias = "toDisplayString")]
    fn to_display_string(self, include_alpha: bool) -> String;
    /// Strict parse of exactly eight hex digits (either case).
    /// ```
    /// use syrp_gfx::ColourExt;
    /// assert_eq!(syrp_gfx_api::Colour::from_string("ff0000ff")?.argb(), 0xff00_00ff);
    /// assert!(syrp_gfx_api::Colour::from_string("ff00zzff").is_err());
    /// # Ok::<(), syrp_gfx::ColourError>(())
    /// ```
    #[doc(alias = "fromString")]
    fn from_string(text: &str) -> Result<Self, ColourError>;
    /// Lenient parse. Syrp's choice: read leading hex digits (at most eight, after trimming
    /// white space); stop at the first other character; no digits gives transparent black; fewer
    /// than eight digits are the number's low bits, so `"ff"` is `0x000000ff`.
    /// ```
    /// use syrp_gfx::ColourExt;
    /// assert_eq!(syrp_gfx_api::Colour::from_string_lenient(" ff00zz").argb(), 0x0000_ff00);
    /// assert_eq!(syrp_gfx_api::Colour::from_string_lenient("zz").argb(), 0);
    /// ```
    fn from_string_lenient(text: &str) -> Self;
}

impl ColourExt for Colour {
    fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Colour::from_rgba(r, g, b, 255)
    }
    fn from_rgb_float_alpha(r: u8, g: u8, b: u8, alpha: f32) -> Self {
        Colour::from_rgba(r, g, b, byte(alpha))
    }
    fn from_float_rgba(r: f32, g: f32, b: f32, alpha: f32) -> Self {
        Colour::from_rgba(byte(r), byte(g), byte(b), byte(alpha))
    }
    fn from_hsb(hue: f32, saturation: f32, brightness: f32, alpha: f32) -> Self {
        let [r, g, b] = rgb_from_hsv(hue, saturation, brightness);
        Colour::from_rgba(r, g, b, byte(alpha))
    }
    fn from_hsl(hue: f32, saturation: f32, lightness: f32, alpha: f32) -> Self {
        let [r, g, b] = rgb_from_hsl(hue, saturation, lightness);
        Colour::from_rgba(r, g, b, byte(alpha))
    }
    fn grey_level(level: f32) -> Self {
        let v = byte(level);
        Colour::from_rgba(v, v, v, 255)
    }

    fn red(self) -> u8 {
        self.to_rgba()[0]
    }
    fn green(self) -> u8 {
        self.to_rgba()[1]
    }
    fn blue(self) -> u8 {
        self.to_rgba()[2]
    }
    fn alpha(self) -> u8 {
        self.to_rgba()[3]
    }
    fn float_red(self) -> f32 {
        f(self.red())
    }
    fn float_green(self) -> f32 {
        f(self.green())
    }
    fn float_blue(self) -> f32 {
        f(self.blue())
    }
    fn float_alpha(self) -> f32 {
        f(self.alpha())
    }
    fn is_opaque(self) -> bool {
        self.alpha() == 255
    }
    fn is_transparent(self) -> bool {
        self.alpha() == 0
    }

    fn hue(self) -> f32 {
        self.hsb().0
    }
    fn saturation(self) -> f32 {
        self.hsb().1
    }
    fn saturation_hsl(self) -> f32 {
        self.hsl().1
    }
    fn brightness(self) -> f32 {
        self.hsb().2
    }
    fn lightness(self) -> f32 {
        self.hsl().2
    }
    fn perceived_brightness(self) -> f32 {
        0.299 * self.float_red() + 0.587 * self.float_green() + 0.114 * self.float_blue()
    }
    fn hsb(self) -> (f32, f32, f32) {
        let [r, g, b, _] = self.to_rgba();
        hsb_of([r, g, b])
    }
    fn hsl(self) -> (f32, f32, f32) {
        let [r, g, b, _] = self.to_rgba();
        hsl_of([r, g, b])
    }

    fn with_alpha(self, alpha: f32) -> Self {
        self.with_alpha_u8(byte(alpha))
    }
    fn with_alpha_u8(self, alpha: u8) -> Self {
        let [r, g, b, _] = self.to_rgba();
        Colour::from_rgba(r, g, b, alpha)
    }
    fn with_multiplied_alpha(self, multiplier: f32) -> Self {
        let m = if multiplier.is_nan() {
            0.0
        } else {
            multiplier.max(0.0)
        };
        self.with_alpha(self.float_alpha() * m)
    }
    fn with_hue(self, hue: f32) -> Self {
        let (_, s, v) = self.hsb();
        Colour::from_hsb(hue, s, v, self.float_alpha()).with_alpha_u8(self.alpha())
    }
    fn with_saturation(self, saturation: f32) -> Self {
        let (h, _, v) = self.hsb();
        Colour::from_hsb(h, saturation, v, 1.0).with_alpha_u8(self.alpha())
    }
    fn with_saturation_hsl(self, saturation: f32) -> Self {
        let (h, _, l) = self.hsl();
        Colour::from_hsl(h, saturation, l, 1.0).with_alpha_u8(self.alpha())
    }
    fn with_brightness(self, brightness: f32) -> Self {
        let (h, s, _) = self.hsb();
        Colour::from_hsb(h, s, brightness, 1.0).with_alpha_u8(self.alpha())
    }
    fn with_lightness(self, lightness: f32) -> Self {
        let (h, s, _) = self.hsl();
        Colour::from_hsl(h, s, lightness, 1.0).with_alpha_u8(self.alpha())
    }
    fn with_rotated_hue(self, amount: f32) -> Self {
        let amount = if amount.is_finite() { amount } else { 0.0 };
        let h = (self.hue() + amount).rem_euclid(1.0);
        self.with_hue(h)
    }
    fn with_multiplied_saturation(self, multiplier: f32) -> Self {
        self.with_saturation(self.saturation() * multiplier)
    }
    fn with_multiplied_brightness(self, multiplier: f32) -> Self {
        self.with_brightness(self.brightness() * multiplier)
    }

    fn brighter(self, amount: f32) -> Self {
        let a = if amount.is_nan() {
            0.0
        } else {
            amount.max(0.0)
        };
        let b = self.brightness();
        // A black colour has no hue or saturation to keep, so it brightens to a grey.
        self.with_brightness(1.0 - (1.0 - b) / (1.0 + a))
    }
    fn darker(self, amount: f32) -> Self {
        let a = if amount.is_nan() {
            0.0
        } else {
            amount.max(0.0)
        };
        self.with_brightness(self.brightness() / (1.0 + a))
    }
    fn contrasting(self, amount: f32) -> Self {
        let target = if self.perceived_brightness() >= 0.5 {
            Colour::BLACK
        } else {
            Colour::WHITE
        };
        let p = unit(amount);
        let [r, g, b, _] = self.to_rgba();
        let [tr, tg, tb, _] = target.to_rgba();
        Colour::from_rgba(
            lerp8(r, tr, p),
            lerp8(g, tg, p),
            lerp8(b, tb, p),
            self.alpha(),
        )
    }
    fn contrasting_with(self, target: Self, min_contrast: f32) -> Self {
        let min = unit(min_contrast);
        let (me, tb) = (self.perceived_brightness(), target.perceived_brightness());
        if (tb - me).abs() >= min {
            return target;
        }
        // Perceived brightness is linear in the channels, so blending towards white or black
        // moves it linearly and the blend needed has a closed form.
        let lighten_first = tb >= me;
        for lighten in [lighten_first, !lighten_first] {
            let (end, want) = if lighten {
                (1.0, me + min)
            } else {
                (0.0, me - min)
            };
            if (lighten && want <= 1.0) || (!lighten && want >= 0.0) {
                let p = ((want - tb) / (end - tb)).clamp(0.0, 1.0);
                let end_colour = if lighten {
                    Colour::WHITE
                } else {
                    Colour::BLACK
                };
                return target.interpolated_with(end_colour.with_alpha_u8(target.alpha()), p);
            }
        }
        // Neither side reaches the contrast: go as far as possible on the better side.
        let end_colour = if me < 0.5 {
            Colour::WHITE
        } else {
            Colour::BLACK
        };
        end_colour.with_alpha_u8(target.alpha())
    }
    fn contrasting_both(a: Self, b: Self) -> Self {
        let (pa, pb) = (a.perceived_brightness(), b.perceived_brightness());
        let score = |c: Colour| {
            let p = c.perceived_brightness();
            (p - pa).abs().min((p - pb).abs())
        };
        let mut best = Colour::BLACK;
        for c in [colours::GREY, Colour::WHITE] {
            if score(c) > score(best) {
                best = c;
            }
        }
        best
    }
    fn interpolated_with(self, other: Self, proportion: f32) -> Self {
        let p = unit(proportion);
        let (a, b) = (self.to_rgba(), other.to_rgba());
        Colour::from_rgba(
            lerp8(a[0], b[0], p),
            lerp8(a[1], b[1], p),
            lerp8(a[2], b[2], p),
            lerp8(a[3], b[3], p),
        )
    }
    fn overlaid_with(self, foreground: Self) -> Self {
        let (fa, ba) = (foreground.float_alpha(), self.float_alpha());
        let out_a = fa + ba * (1.0 - fa);
        if out_a <= 0.0 {
            return Colour::TRANSPARENT;
        }
        let (fg, bg) = (foreground.to_rgba(), self.to_rgba());
        let mix = |i: usize| {
            let v = (f32::from(fg[i]) * fa + f32::from(bg[i]) * ba * (1.0 - fa)) / out_a;
            v.round().clamp(0.0, 255.0) as u8
        };
        Colour::from_rgba(mix(0), mix(1), mix(2), byte(out_a))
    }
    fn greyscale(self) -> Self {
        let v = byte(self.perceived_brightness());
        Colour::from_rgba(v, v, v, self.alpha())
    }

    fn to_string_hex(self) -> String {
        format!("{:08x}", self.argb())
    }
    fn to_display_string(self, include_alpha: bool) -> String {
        if include_alpha {
            format!("{:08X}", self.argb())
        } else {
            format!("{:06X}", self.argb() & 0x00ff_ffff)
        }
    }
    fn from_string(text: &str) -> Result<Self, ColourError> {
        let n = text.chars().count();
        if n != 8 {
            return Err(ColourError::BadLength(n));
        }
        if !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ColourError::BadDigit);
        }
        u32::from_str_radix(text, 16)
            .map(Colour::from_argb)
            .map_err(|_| ColourError::BadDigit)
    }
    fn from_string_lenient(text: &str) -> Self {
        let digits: String = text
            .trim()
            .chars()
            .take_while(char::is_ascii_hexdigit)
            .take(8)
            .collect();
        Colour::from_argb(u32::from_str_radix(&digits, 16).unwrap_or(0))
    }
}

/// The named colour for `name` (case-insensitive), or `default` when the name is unknown.
/// ```
/// use syrp_gfx::{colour_from_name, colours};
/// assert_eq!(colour_from_name("Red", colours::BLACK), colours::RED);
/// assert_eq!(colour_from_name("not a colour", colours::BLACK), colours::BLACK);
/// ```
#[doc(alias = "findColourForName")]
pub fn colour_from_name(name: &str, default: Colour) -> Colour {
    colours::find_by_name(name).unwrap_or(default)
}
