// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`FontOptions`]: a description of a font.

use crate::{DefaultFamily, FontFeature, FontTag, FontVariation, Typeface, TypefaceMetricsKind};

/// A float that can be compared and hashed: never NaN, and never `-0.0`.
#[derive(Clone, Copy, Debug)]
struct Number(f32);

impl Number {
    fn new(value: f32) -> Self {
        // Adding 0.0 turns -0.0 into 0.0.
        Number(if value.is_finite() { value + 0.0 } else { 0.0 })
    }

    fn positive(value: f32) -> Self {
        Self::new(value.max(0.0))
    }
}

impl PartialEq for Number {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}

impl Eq for Number {}

impl std::hash::Hash for Number {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.0.to_bits().hash(state);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Size {
    Height(Number),
    Points(Number),
}

/// What a [`Font`](crate::Font) should be: family, style, size and spacing.
///
/// Every `with_` method takes the options and returns them changed. The defaults are the
/// default sans-serif family, the `Regular` style, a height of 14 pixels, portable metrics, no
/// extra kerning, a horizontal scale of 1, no underline, and fallback on with no families of
/// its own.
///
/// A size is either a *height*, from the top of the ascent to the bottom of the descent, or a
/// *point height*, the size of the em square. Both are in pixels. Setting one unsets the other.
///
/// Numbers that are not finite count as 0, and so do negative sizes.
///
/// ```
/// use syrp_text::{FontOptions, TypefaceMetricsKind};
/// let title = FontOptions::new().with_name("Inter").with_style("Bold").with_height(24.0);
/// assert_eq!(title.height(), Some(24.0));
/// assert_eq!(title.point_height(), None);
/// assert_eq!(title.metrics_kind(), TypefaceMetricsKind::Portable);
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FontOptions {
    name: String,
    style: String,
    typeface: Option<Typeface>,
    size: Size,
    kerning: Number,
    horizontal_scale: Number,
    underline: bool,
    metrics_kind: TypefaceMetricsKind,
    fallback_enabled: bool,
    fallbacks: Vec<String>,
    variations: Vec<FontVariation>,
    features: Vec<FontFeature>,
}

impl Default for FontOptions {
    fn default() -> Self {
        FontOptions {
            name: DefaultFamily::SansSerif.placeholder().to_owned(),
            style: "Regular".to_owned(),
            typeface: None,
            size: Size::Height(Number(14.0)),
            kerning: Number(0.0),
            horizontal_scale: Number(1.0),
            underline: false,
            metrics_kind: TypefaceMetricsKind::Portable,
            fallback_enabled: true,
            fallbacks: Vec::new(),
            variations: Vec::new(),
            features: Vec::new(),
        }
    }
}

impl FontOptions {
    /// The default options.
    /// ```
    /// use syrp_text::FontOptions;
    /// assert_eq!(FontOptions::new(), FontOptions::default());
    /// ```
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the family, or a [`DefaultFamily::placeholder`]. Ignored while there is a typeface.
    /// ```
    /// assert_eq!(syrp_text::FontOptions::new().with_name("Inter").name(), "Inter");
    /// ```
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Sets the style within the family, such as `Bold Italic`. Ignored while there is a
    /// typeface, or variations that set the style themselves.
    /// ```
    /// assert_eq!(syrp_text::FontOptions::new().with_style("Light").style(), "Light");
    /// ```
    #[must_use]
    pub fn with_style(mut self, style: impl Into<String>) -> Self {
        self.style = style.into();
        self
    }

    /// Sets the typeface itself, which comes before the name and style. This removes any
    /// variations set so far; ones set afterwards apply to this typeface. `None` goes back to
    /// the name and style.
    /// ```
    /// # fn f(face: syrp_text::Typeface) {
    /// let options = syrp_text::FontOptions::new().with_typeface(face);
    /// # }
    /// ```
    #[must_use]
    pub fn with_typeface(mut self, typeface: impl Into<Option<Typeface>>) -> Self {
        self.typeface = typeface.into();
        if self.typeface.is_some() {
            self.variations.clear();
        }
        self
    }

    /// Sets the height in pixels, from the top of the ascent to the bottom of the descent.
    /// ```
    /// let options = syrp_text::FontOptions::new().with_point_height(9.0).with_height(12.0);
    /// assert_eq!((options.height(), options.point_height()), (Some(12.0), None));
    /// ```
    #[must_use]
    pub fn with_height(mut self, height: f32) -> Self {
        self.size = Size::Height(Number::positive(height));
        self
    }

    /// Sets the size of the em square in pixels, which other programs call the font size.
    /// ```
    /// let options = syrp_text::FontOptions::new().with_point_height(9.0);
    /// assert_eq!((options.height(), options.point_height()), (None, Some(9.0)));
    /// ```
    #[must_use]
    pub fn with_point_height(mut self, height: f32) -> Self {
        self.size = Size::Points(Number::positive(height));
        self
    }

    /// Sets the extra space between characters, as a proportion of the font's height. Negative
    /// values move characters closer together.
    /// ```
    /// assert_eq!(syrp_text::FontOptions::new().with_kerning(0.1).kerning(), 0.1);
    /// ```
    #[doc(alias = "withKerningFactor")]
    #[must_use]
    pub fn with_kerning(mut self, factor: f32) -> Self {
        self.kerning = Number::new(factor);
        self
    }

    /// Sets how much to stretch the text sideways. 1 is the normal width.
    /// ```
    /// let narrow = syrp_text::FontOptions::new().with_horizontal_scale(0.8);
    /// assert_eq!(narrow.horizontal_scale(), 0.8);
    /// ```
    #[must_use]
    pub fn with_horizontal_scale(mut self, scale: f32) -> Self {
        self.horizontal_scale = Number::new(scale);
        self
    }

    /// Turns the underline on or off.
    /// ```
    /// assert!(syrp_text::FontOptions::new().with_underline(true).underline());
    /// ```
    #[must_use]
    pub fn with_underline(mut self, underline: bool) -> Self {
        self.underline = underline;
        self
    }

    /// Sets which of the typeface's metrics to use.
    /// ```
    /// use syrp_text::{FontOptions, TypefaceMetricsKind};
    /// let old = FontOptions::new().with_metrics_kind(TypefaceMetricsKind::Legacy);
    /// assert_eq!(old.metrics_kind(), TypefaceMetricsKind::Legacy);
    /// ```
    #[must_use]
    pub fn with_metrics_kind(mut self, kind: TypefaceMetricsKind) -> Self {
        self.metrics_kind = kind;
        self
    }

    /// Sets whether characters that the typeface lacks are drawn with other fonts.
    /// ```
    /// assert!(!syrp_text::FontOptions::new().with_fallback_enabled(false).fallback_enabled());
    /// ```
    #[must_use]
    pub fn with_fallback_enabled(mut self, enabled: bool) -> Self {
        self.fallback_enabled = enabled;
        self
    }

    /// Sets the families to try, in order, for characters that the typeface lacks.
    /// ```
    /// let options = syrp_text::FontOptions::new().with_fallbacks(["Noto Sans JP", "Symbols"]);
    /// assert_eq!(options.fallbacks(), ["Noto Sans JP", "Symbols"]);
    /// ```
    #[must_use]
    pub fn with_fallbacks<S: Into<String>>(
        mut self,
        families: impl IntoIterator<Item = S>,
    ) -> Self {
        self.fallbacks = families.into_iter().map(Into::into).collect();
        self
    }

    /// Sets one axis of a variable font, replacing any earlier setting of that axis.
    /// ```
    /// use syrp_text::{FontOptions, FontTag, FontVariation};
    /// let weight = |w| FontVariation::new(FontTag::new(b"wght"), w);
    /// let options = FontOptions::new().with_variation(weight(300.0)).with_variation(weight(650.0));
    /// assert_eq!(options.variations(), [weight(650.0)]);
    /// ```
    #[doc(alias = "withVariableSetting")]
    #[doc(alias = "withVariableSettings")]
    #[must_use]
    pub fn with_variation(mut self, variation: FontVariation) -> Self {
        self.variations.retain(|v| v.tag() != variation.tag());
        let at = self
            .variations
            .partition_point(|v| v.tag() < variation.tag());
        self.variations.insert(at, variation);
        self
    }

    /// Removes every axis setting, so that the style chooses them again.
    /// ```
    /// use syrp_text::{FontOptions, FontTag, FontVariation};
    /// let wide = FontVariation::new(FontTag::new(b"wdth"), 120.0);
    /// let options = FontOptions::new().with_variation(wide);
    /// assert!(options.without_variations().variations().is_empty());
    /// ```
    #[must_use]
    pub fn without_variations(mut self) -> Self {
        self.variations.clear();
        self
    }

    /// Sets one OpenType feature for the whole text, replacing any earlier setting of it.
    /// Features that are on by default, such as `liga`, stay on until they are turned off here.
    /// ```
    /// use syrp_text::{FontFeature, FontOptions, FontTag};
    /// let no_ligatures = FontFeature::off(FontTag::new(b"liga"));
    /// let options = FontOptions::new().with_feature(no_ligatures);
    /// assert_eq!(options.features(), [no_ligatures]);
    /// ```
    #[doc(alias = "withFeatureSetting")]
    #[doc(alias = "withFeatureEnabled")]
    #[doc(alias = "withFeatureDisabled")]
    #[must_use]
    pub fn with_feature(mut self, feature: FontFeature) -> Self {
        self = self.without_feature(feature.tag());
        let at = self.features.partition_point(|f| f.tag() < feature.tag());
        self.features.insert(at, feature);
        self
    }

    /// Removes the setting of one feature, which puts it back to its default.
    /// ```
    /// use syrp_text::{FontFeature, FontOptions, FontTag};
    /// let small_caps = FontTag::new(b"smcp");
    /// let options = FontOptions::new().with_feature(FontFeature::on(small_caps));
    /// assert_eq!(options.without_feature(small_caps), FontOptions::new());
    /// ```
    #[doc(alias = "withFeatureRemoved")]
    #[must_use]
    pub fn without_feature(mut self, tag: FontTag) -> Self {
        self.features.retain(|f| f.tag() != tag);
        self
    }

    /// The family.
    /// ```
    /// assert_eq!(syrp_text::FontOptions::new().name(), "sans-serif");
    /// ```
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The style.
    /// ```
    /// assert_eq!(syrp_text::FontOptions::new().style(), "Regular");
    /// ```
    pub fn style(&self) -> &str {
        &self.style
    }

    /// The typeface, if one was set.
    /// ```
    /// assert!(syrp_text::FontOptions::new().typeface().is_none());
    /// ```
    pub fn typeface(&self) -> Option<&Typeface> {
        self.typeface.as_ref()
    }

    /// The height in pixels, or `None` when a point height is set.
    /// ```
    /// assert_eq!(syrp_text::FontOptions::new().height(), Some(14.0));
    /// ```
    pub fn height(&self) -> Option<f32> {
        match self.size {
            Size::Height(height) => Some(height.0),
            Size::Points(_) => None,
        }
    }

    /// The point height in pixels, or `None` when a height is set.
    /// ```
    /// assert_eq!(syrp_text::FontOptions::new().point_height(), None);
    /// ```
    pub fn point_height(&self) -> Option<f32> {
        match self.size {
            Size::Height(_) => None,
            Size::Points(height) => Some(height.0),
        }
    }

    /// The extra space between characters, as a proportion of the font's height.
    /// ```
    /// assert_eq!(syrp_text::FontOptions::new().kerning(), 0.0);
    /// ```
    pub fn kerning(&self) -> f32 {
        self.kerning.0
    }

    /// The sideways stretch.
    /// ```
    /// assert_eq!(syrp_text::FontOptions::new().horizontal_scale(), 1.0);
    /// ```
    pub fn horizontal_scale(&self) -> f32 {
        self.horizontal_scale.0
    }

    /// Whether text is underlined.
    /// ```
    /// assert!(!syrp_text::FontOptions::new().underline());
    /// ```
    pub fn underline(&self) -> bool {
        self.underline
    }

    /// Which of the typeface's metrics are used.
    /// ```
    /// let kind = syrp_text::FontOptions::new().metrics_kind();
    /// assert_eq!(kind, syrp_text::TypefaceMetricsKind::Portable);
    /// ```
    pub fn metrics_kind(&self) -> TypefaceMetricsKind {
        self.metrics_kind
    }

    /// Whether characters that the typeface lacks are drawn with other fonts.
    /// ```
    /// assert!(syrp_text::FontOptions::new().fallback_enabled());
    /// ```
    pub fn fallback_enabled(&self) -> bool {
        self.fallback_enabled
    }

    /// The families to try for characters that the typeface lacks.
    /// ```
    /// assert!(syrp_text::FontOptions::new().fallbacks().is_empty());
    /// ```
    pub fn fallbacks(&self) -> &[String] {
        &self.fallbacks
    }

    /// The axis settings, sorted by tag.
    /// ```
    /// assert!(syrp_text::FontOptions::new().variations().is_empty());
    /// ```
    #[doc(alias = "getVariableSettings")]
    pub fn variations(&self) -> &[FontVariation] {
        &self.variations
    }

    /// The feature settings, sorted by tag. Defaults are not listed.
    /// ```
    /// assert!(syrp_text::FontOptions::new().features().is_empty());
    /// ```
    #[doc(alias = "getFeatureSettings")]
    pub fn features(&self) -> &[FontFeature] {
        &self.features
    }
}
