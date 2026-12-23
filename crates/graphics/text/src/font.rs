// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`Font`]: a typeface at a size, chosen by [`FontOptions`].

use std::fmt;
use std::sync::{Arc, OnceLock};

use syrp_gfx_api::FontHandle;

use crate::lines::single_line;
use crate::{
    DefaultFamily, Direction, FontCollection, FontMatch, FontOptions, FontRegistry, FontVariation,
    Line, ShapedGlyph, ShapedParagraph, Typeface, TypefaceMetrics,
};

/// The metrics of a font that found no typeface at all, so that layout still has a line height.
const NO_TYPEFACE: TypefaceMetrics = TypefaceMetrics::from_em(0.8, 0.2, 0.0);

/// A font to draw text with: [`FontOptions`], and the typeface they lead to.
///
/// A `Font` is a small shared value, cheap to clone, and usable from any thread. Its typeface
/// is looked up the first time it is needed and then kept, so a font does not change when
/// fonts are installed or registered later.
///
/// Two fonts are equal when their options are equal and they use the same [`FontCollection`].
///
/// ```no_run
/// use syrp_text::{Font, FontOptions};
/// let body = Font::new(FontOptions::new().with_height(16.0));
/// let strong = body.with_bold(true);
/// println!("{} pixels above the baseline", strong.ascent());
/// ```
#[derive(Clone)]
pub struct Font(Arc<Inner>);

struct Inner {
    options: FontOptions,
    collection: FontCollection,
    found: OnceLock<Option<FontMatch>>,
    metrics: OnceLock<TypefaceMetrics>,
}

impl Font {
    /// A font from the installed fonts ([`FontCollection::system`]).
    /// ```
    /// use syrp_text::{Font, FontOptions};
    /// assert_eq!(Font::new(FontOptions::new()).options().height(), Some(14.0));
    /// ```
    pub fn new(options: FontOptions) -> Self {
        Self::new_in(options, &FontCollection::system())
    }

    /// A font from a given collection.
    /// ```no_run
    /// use syrp_text::{Font, FontCollection, FontOptions};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let fonts = FontCollection::from_fonts([std::fs::read("Inter.ttf")?])?;
    /// let font = Font::new_in(FontOptions::new().with_name("Inter"), &fonts);
    /// # Ok(())
    /// # }
    /// ```
    pub fn new_in(options: FontOptions, collection: &FontCollection) -> Self {
        Font(Arc::new(Inner {
            options,
            collection: collection.clone(),
            found: OnceLock::new(),
            metrics: OnceLock::new(),
        }))
    }

    /// The options this font was made from.
    /// ```
    /// # fn f(font: &syrp_text::Font) {
    /// let underlined = font.options().underline();
    /// # }
    /// ```
    pub fn options(&self) -> &FontOptions {
        &self.0.options
    }

    /// The collection this font looks its typeface up in.
    /// ```
    /// # fn f(font: &syrp_text::Font) {
    /// let styles = font.collection().typeface_styles(font.options().name());
    /// # }
    /// ```
    pub fn collection(&self) -> &FontCollection {
        &self.0.collection
    }

    /// The font's main typeface. An unknown family gives the default sans-serif one. `None`
    /// only when the collection has no usable font at all.
    ///
    /// The first call can list the installed fonts: see [`FontCollection::preload`].
    /// ```
    /// # fn f(font: &syrp_text::Font) {
    /// let family = font.typeface().map(|face| face.family());
    /// # }
    /// ```
    #[doc(alias = "getTypefacePtr")]
    pub fn typeface(&self) -> Option<&Typeface> {
        self.found().map(FontMatch::typeface)
    }

    /// The settings to draw a variable typeface with: those of the options, or those that give
    /// the style. Only axes the typeface has, clamped to their range, sorted by tag, and
    /// without settings that equal the default.
    /// ```
    /// # fn f(font: &syrp_text::Font) {
    /// let is_default_instance = font.variations().is_empty();
    /// # }
    /// ```
    pub fn variations(&self) -> &[FontVariation] {
        self.found().map_or(&[], FontMatch::variations)
    }

    /// The typeface's metrics, of the kind the options ask for, with the
    /// [`variations`](Self::variations) applied.
    /// ```
    /// # fn f(font: &syrp_text::Font) {
    /// let line_gap = font.metrics().line_gap() * font.height();
    /// # }
    /// ```
    pub fn metrics(&self) -> TypefaceMetrics {
        let kind = self.options().metrics_kind();
        let metrics = |found: &FontMatch| found.typeface().metrics_at(kind, found.variations());
        *(self.0.metrics).get_or_init(|| self.found().map_or(NO_TYPEFACE, metrics))
    }

    /// The height in pixels, from the top of the ascent to the bottom of the descent.
    /// ```
    /// use syrp_text::{Font, FontOptions};
    /// assert_eq!(Font::new(FontOptions::new().with_height(20.0)).height(), 20.0);
    /// ```
    pub fn height(&self) -> f32 {
        match self.options().point_height() {
            Some(points) => {
                let metrics = self.metrics();
                points * (metrics.em_ascent() + metrics.em_descent())
            }
            None => self.options().height().unwrap_or_default(),
        }
    }

    /// The point height: the size of the em square in pixels, which glyph sizes are given in.
    /// 0 for a height of a typeface that has no height itself.
    /// ```
    /// use syrp_text::{Font, FontOptions};
    /// let font = Font::new(FontOptions::new().with_point_height(20.0));
    /// assert_eq!(font.height_in_points(), 20.0);
    /// ```
    #[doc(alias = "getHeightInPoints")]
    pub fn height_in_points(&self) -> f32 {
        match self.options().point_height() {
            Some(points) => points,
            None => {
                let factor = self.metrics().height_to_points();
                if factor.is_finite() {
                    self.height() * factor
                } else {
                    0.0
                }
            }
        }
    }

    /// The distance from the baseline to the top of the font, in pixels.
    /// ```
    /// # fn f(font: &syrp_text::Font) {
    /// let baseline_y = 10.0 + font.ascent();
    /// # }
    /// ```
    pub fn ascent(&self) -> f32 {
        self.height() * self.metrics().ascent()
    }

    /// The distance from the baseline to the bottom of the font, in pixels: the height less
    /// the ascent.
    /// ```
    /// # fn f(font: &syrp_text::Font) {
    /// assert_eq!(font.descent(), font.height() - font.ascent());
    /// # }
    /// ```
    pub fn descent(&self) -> f32 {
        self.height() - self.ascent()
    }

    /// This font at another height in pixels.
    /// ```
    /// use syrp_text::{Font, FontOptions};
    /// assert_eq!(Font::new(FontOptions::new()).with_height(30.0).height(), 30.0);
    /// ```
    #[must_use]
    pub fn with_height(&self, height: f32) -> Self {
        self.resized(self.options().clone().with_height(height))
    }

    /// This font at another point height.
    /// ```
    /// use syrp_text::{Font, FontOptions};
    /// let font = Font::new(FontOptions::new()).with_point_height(30.0);
    /// assert_eq!(font.height_in_points(), 30.0);
    /// ```
    #[must_use]
    pub fn with_point_height(&self, height: f32) -> Self {
        self.resized(self.options().clone().with_point_height(height))
    }

    /// This font in another style of its family.
    /// ```
    /// use syrp_text::{Font, FontOptions};
    /// let light = Font::new(FontOptions::new()).with_style("Light");
    /// assert_eq!(light.options().style(), "Light");
    /// ```
    #[must_use]
    pub fn with_style(&self, style: &str) -> Self {
        Self::new_in(self.options().clone().with_style(style), self.collection())
    }

    /// This font in bold or not, still italic if it was. It becomes one of the four styles
    /// `Regular`, `Bold`, `Italic` and `Bold Italic`. Without a bold face, the family gives
    /// its nearest one.
    /// ```
    /// use syrp_text::{Font, FontOptions};
    /// let font = Font::new(FontOptions::new().with_style("Italic")).with_bold(true);
    /// assert_eq!(font.options().style(), "Bold Italic");
    /// ```
    #[doc(alias = "boldened")]
    #[must_use]
    pub fn with_bold(&self, bold: bool) -> Self {
        self.with_style(style_name(bold, self.is_italic()))
    }

    /// This font in italics or upright, still bold if it was. See
    /// [`with_bold`](Self::with_bold).
    /// ```
    /// use syrp_text::{Font, FontOptions};
    /// let font = Font::new(FontOptions::new()).with_italic(true);
    /// assert!(font.is_italic() && !font.is_bold());
    /// ```
    #[doc(alias = "italicised")]
    #[must_use]
    pub fn with_italic(&self, italic: bool) -> Self {
        self.with_style(style_name(self.is_bold(), italic))
    }

    /// Whether the style asked for is bold: its name has the word `bold` in it.
    /// `Semi Bold` and `Extra Bold` count too, and [`with_bold`](Self::with_bold) loses such a weight.
    /// ```
    /// use syrp_text::{Font, FontOptions};
    /// assert!(Font::new(FontOptions::new().with_style("Semi Bold")).is_bold());
    /// ```
    pub fn is_bold(&self) -> bool {
        self.style_has("bold")
    }

    /// Whether the style asked for is slanted: its name has the word `italic` or `oblique`.
    /// ```
    /// use syrp_text::{Font, FontOptions};
    /// assert!(Font::new(FontOptions::new().with_style("Bold Oblique")).is_italic());
    /// ```
    pub fn is_italic(&self) -> bool {
        self.style_has("italic") || self.style_has("oblique")
    }

    /// The handle to draw this font's glyphs with. It stands for the typeface and its
    /// variations, not the size, so equal fonts get equal handles, and so do fonts that
    /// differ only in size or spacing.
    ///
    /// A font without a typeface gets [`FontRegistry::NO_FONT`].
    /// ```
    /// use syrp_text::{Font, FontCollection, FontOptions, FontRegistry};
    /// let fonts = FontCollection::from_fonts::<Vec<u8>>([]).unwrap();
    /// let font = Font::new_in(FontOptions::new(), &fonts);
    /// assert_eq!(font.handle(&FontRegistry::new()), FontRegistry::NO_FONT);
    /// ```
    pub fn handle(&self, registry: &FontRegistry) -> FontHandle {
        match self.found() {
            Some(found) => registry.register(found.typeface(), found.variations()),
            None => FontRegistry::NO_FONT,
        }
    }

    /// The width of `text` on one line in pixels: the sum of its glyphs' advances, after
    /// shaping and fallback. Spaces at either end count, and line breaks take no space.
    ///
    /// To lay the text out as well, make a [`ShapedParagraph`], which shapes it only once.
    /// ```
    /// use syrp_text::{Font, FontOptions};
    /// let font = Font::new(FontOptions::new());
    /// assert_eq!(font.string_width(""), 0.0);
    /// ```
    #[doc(alias = "getStringWidth")]
    #[doc(alias = "getStringWidthFloat")]
    pub fn string_width(&self, text: &str) -> f32 {
        self.line_of(text).shaped().width()
    }

    /// The glyphs of `text` on one line, from left to right, each with the x to draw it at. The
    /// text starts at 0 and is [`string_width`](Self::string_width) wide.
    ///
    /// Glyph numbers belong to the font's own typeface only while that has all of the text. With
    /// fallback, use [`ShapedParagraph`] and [`Line::shaped`], which tell the typefaces apart.
    /// ```no_run
    /// use syrp_text::{Font, FontOptions};
    /// let font = Font::new(FontOptions::new());
    /// for (glyph, x) in font.glyph_positions("Tempo") {
    ///     println!("byte {} is drawn at {x}", glyph.cluster());
    /// }
    /// ```
    #[doc(alias = "getGlyphPositions")]
    pub fn glyph_positions(&self, text: &str) -> Vec<(ShapedGlyph, f32)> {
        let line = self.line_of(text);
        let mut pen = 0.0;
        let place = |glyph: &ShapedGlyph| {
            let x = pen + glyph.offset().x;
            pen += glyph.advance();
            (*glyph, x)
        };
        line.shaped().glyphs().iter().map(place).collect()
    }

    fn line_of(&self, text: &str) -> Line {
        single_line(&ShapedParagraph::new(self, text, Direction::Auto, None))
    }

    /// The same font with another size or stretch, which keeps a typeface already found.
    pub(crate) fn resized(&self, options: FontOptions) -> Self {
        Font(Arc::new(Inner {
            options,
            collection: self.0.collection.clone(),
            found: self.0.found.clone(),
            metrics: self.0.metrics.clone(),
        }))
    }

    /// The style to look for in fallback families, to go with this font's own typeface.
    pub(crate) fn fallback_style(&self) -> &str {
        match self.options().typeface() {
            Some(face) => face.style(),
            // As for the font's own typeface.
            None if !self.options().variations().is_empty() => "Regular",
            None => self.options().style(),
        }
    }

    /// A fallback face with this font's own settings on top of those that make up the style.
    pub(crate) fn varied(&self, found: FontMatch) -> FontMatch {
        let requested = self.options().variations();
        if requested.is_empty() {
            return found;
        }
        // The last setting of an axis counts.
        let settings = [found.variations(), requested].concat();
        let settings = found.typeface().supported(&settings);
        FontMatch::new(found.typeface().clone(), settings)
    }

    fn style_has(&self, word: &str) -> bool {
        self.options().style().to_lowercase().contains(word)
    }

    pub(crate) fn found(&self) -> Option<&FontMatch> {
        let find = || {
            let Inner {
                options,
                collection,
                ..
            } = &*self.0;
            let (typeface, style) = match options.typeface() {
                Some(face) => (Some(FontMatch::new(face.clone(), Vec::new())), ""),
                // Variations set by hand take the place of the style.
                None if !options.variations().is_empty() => (None, "Regular"),
                None => (None, options.style()),
            };
            let default = DefaultFamily::SansSerif.placeholder();
            let found = typeface
                .or_else(|| collection.find(options.name(), style))
                .or_else(|| collection.find(default, style))?;
            if options.variations().is_empty() {
                return Some(found);
            }
            let face = found.typeface();
            Some(FontMatch::new(
                face.clone(),
                face.supported(options.variations()),
            ))
        };
        self.0.found.get_or_init(find).as_ref()
    }
}

fn style_name(bold: bool, italic: bool) -> &'static str {
    match (bold, italic) {
        (false, false) => "Regular",
        (true, false) => "Bold",
        (false, true) => "Italic",
        (true, true) => "Bold Italic",
    }
}

impl From<FontOptions> for Font {
    fn from(options: FontOptions) -> Self {
        Font::new(options)
    }
}

impl PartialEq for Font {
    fn eq(&self, other: &Self) -> bool {
        self.options() == other.options() && self.collection() == other.collection()
    }
}

impl Eq for Font {}

impl std::hash::Hash for Font {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.options().hash(state);
        self.collection().hash(state);
    }
}

impl fmt::Debug for Font {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Shows the typeface only if it has been found, so that printing never lists fonts.
        f.debug_struct("Font")
            .field("options", self.options())
            .field("found", &self.0.found.get())
            .finish()
    }
}
