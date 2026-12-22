// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Variable-font axes and settings.

use std::fmt;

use skrifa::raw::types::Tag;
use skrifa::{FontRef, MetadataProvider};

/// A four-byte OpenType tag, such as `wght` for the weight axis.
///
/// ```
/// use syrp_text::FontTag;
/// let weight = FontTag::new(b"wght");
/// assert_eq!(weight.to_string(), "wght");
/// assert!(FontTag::new(b"wdth") < weight);
/// ```
#[doc(alias = "FontFeatureTag")]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FontTag([u8; 4]);

impl FontTag {
    /// The tag with these bytes.
    /// ```
    /// assert_eq!(syrp_text::FontTag::new(b"slnt").to_bytes(), *b"slnt");
    /// ```
    pub const fn new(bytes: &[u8; 4]) -> Self {
        FontTag(*bytes)
    }

    /// The four bytes.
    /// ```
    /// assert_eq!(syrp_text::FontTag::new(b"ital").to_bytes(), *b"ital");
    /// ```
    pub const fn to_bytes(self) -> [u8; 4] {
        self.0
    }

    pub(crate) fn raw(self) -> Tag {
        Tag::new(&self.0)
    }
}

/// Prints the bytes as text, with anything outside printable ASCII escaped.
impl fmt::Display for FontTag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.escape_ascii())
    }
}

impl fmt::Debug for FontTag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FontTag({self})")
    }
}

/// A value for one axis of a variable font, in the axis's own units.
///
/// A value outside the axis's range is clamped to it, and a setting for an axis the font does
/// not have is ignored, when the setting is applied. Settings compare and hash by tag, then by
/// value, with `-0.0` equal to `0.0` and all NaNs equal, so they can be part of a map key.
///
/// ```
/// use syrp_text::{FontTag, FontVariation};
/// let bold = FontVariation::new(FontTag::new(b"wght"), 700.0);
/// assert_eq!((bold.tag().to_string().as_str(), bold.value()), ("wght", 700.0));
/// ```
#[doc(alias = "FontVariableSetting")]
#[derive(Clone, Copy, Debug)]
pub struct FontVariation {
    tag: FontTag,
    value: f32,
}

impl FontVariation {
    /// The setting of the axis `tag` to `value`.
    /// ```
    /// use syrp_text::{FontTag, FontVariation};
    /// let width = FontTag::new(b"wdth");
    /// assert_eq!(FontVariation::new(width, -0.0), FontVariation::new(width, 0.0));
    /// ```
    pub const fn new(tag: FontTag, value: f32) -> Self {
        let value = if value.is_nan() {
            f32::NAN
        } else if value == 0.0 {
            0.0
        } else {
            value
        };
        FontVariation { tag, value }
    }

    /// The axis.
    /// ```
    /// use syrp_text::{FontTag, FontVariation};
    /// let tag = FontTag::new(b"opsz");
    /// assert_eq!(FontVariation::new(tag, 12.0).tag(), tag);
    /// ```
    pub const fn tag(self) -> FontTag {
        self.tag
    }

    /// The value, in the axis's own units.
    /// ```
    /// use syrp_text::{FontTag, FontVariation};
    /// assert_eq!(FontVariation::new(FontTag::new(b"opsz"), 12.0).value(), 12.0);
    /// ```
    pub const fn value(self) -> f32 {
        self.value
    }
}

impl PartialEq for FontVariation {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for FontVariation {}

impl PartialOrd for FontVariation {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for FontVariation {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.tag.cmp(&other.tag)).then(self.value.total_cmp(&other.value))
    }
}

impl std::hash::Hash for FontVariation {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.tag.hash(state);
        self.value.to_bits().hash(state);
    }
}

/// One axis of a variable font.
///
/// ```no_run
/// # fn main() -> Result<(), syrp_text::TextError> {
/// let face = syrp_text::Typeface::from_path("Variable.ttf", 0)?;
/// for axis in face.variation_axes() {
///     println!("{} {}..={}", axis.tag(), axis.min(), axis.max());
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct VariationAxis {
    tag: FontTag,
    min: f32,
    default: f32,
    max: f32,
    name: String,
}

impl VariationAxis {
    /// The axis tag, to use in a [`FontVariation`].
    /// ```
    /// # fn f(axis: &syrp_text::VariationAxis) {
    /// let light = syrp_text::FontVariation::new(axis.tag(), 300.0);
    /// # }
    /// ```
    pub fn tag(&self) -> FontTag {
        self.tag
    }

    /// The smallest value the axis takes.
    /// ```
    /// # fn f(axis: &syrp_text::VariationAxis) {
    /// assert!(axis.min() <= axis.max());
    /// # }
    /// ```
    pub fn min(&self) -> f32 {
        self.min
    }

    /// The value used when no setting is given.
    /// ```
    /// # fn f(axis: &syrp_text::VariationAxis) {
    /// let regular = syrp_text::FontVariation::new(axis.tag(), axis.default_value());
    /// # }
    /// ```
    #[doc(alias = "getDefaultValueForVariable")]
    pub fn default_value(&self) -> f32 {
        self.default
    }

    /// The largest value the axis takes.
    /// ```
    /// # fn f(axis: &syrp_text::VariationAxis) {
    /// let span = axis.max() - axis.min();
    /// # }
    /// ```
    pub fn max(&self) -> f32 {
        self.max
    }

    /// The name to show for the axis, in English when the font has it. Empty when the font
    /// names no axis.
    /// ```
    /// # fn f(axis: &syrp_text::VariationAxis) {
    /// let label = if axis.name().is_empty() { axis.tag().to_string() } else { axis.name().into() };
    /// # }
    /// ```
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// The font's axes, sorted by tag.
pub(crate) fn axes_of(font: &FontRef<'_>) -> Box<[VariationAxis]> {
    let mut axes: Vec<VariationAxis> = font
        .axes()
        .iter()
        .map(|axis| VariationAxis {
            tag: FontTag(axis.tag().to_be_bytes()),
            min: axis.min_value(),
            default: axis.default_value(),
            max: axis.max_value(),
            name: crate::typeface::name_string(font, axis.name_id()).unwrap_or_default(),
        })
        .collect();
    axes.sort_by_key(|axis| axis.tag);
    axes.into_boxed_slice()
}

/// A named instance: its name, and its settings sorted by tag.
pub(crate) type NamedInstance = (String, Vec<FontVariation>);

/// The font's named instances, in the font's order. Instances without a name are left out.
pub(crate) fn instances_of(font: &FontRef<'_>) -> Box<[NamedInstance]> {
    let tags: Vec<_> = (font.axes().iter())
        .map(|axis| FontTag(axis.tag().to_be_bytes()))
        .collect();
    let named = font.named_instances().iter().filter_map(|instance| {
        let name = crate::typeface::name_string(font, instance.subfamily_name_id())?;
        let values = tags.iter().zip(instance.user_coords());
        let mut settings: Vec<_> = values.map(|(tag, v)| FontVariation::new(*tag, v)).collect();
        settings.sort();
        Some((name, settings))
    });
    named.collect()
}
