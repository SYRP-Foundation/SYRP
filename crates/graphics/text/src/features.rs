// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`FontFeature`]: a setting for an OpenType layout feature.

use crate::FontTag;

/// A setting for one OpenType feature, such as `liga` for ligatures or `smcp` for small
/// capitals. A font without the feature ignores it.
///
/// 0 turns a feature off and 1 turns it on. Some features offer a choice, and take the number
/// of the alternative.
///
/// ```
/// use syrp_text::{FontFeature, FontOptions, FontTag};
/// let small_caps = FontFeature::on(FontTag::new(b"smcp"));
/// let third_swash = FontFeature::new(FontTag::new(b"swsh"), 3);
/// let options = FontOptions::new().with_feature(small_caps).with_feature(third_swash);
/// assert_eq!(options.features().len(), 2);
/// ```
#[doc(alias = "FontFeatureSetting")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FontFeature {
    tag: FontTag,
    value: u32,
}

impl FontFeature {
    /// The feature `tag` set to `value`.
    /// ```
    /// use syrp_text::{FontFeature, FontTag};
    /// let kerning = FontTag::new(b"kern");
    /// assert_eq!(FontFeature::new(kerning, 0), FontFeature::off(kerning));
    /// ```
    pub const fn new(tag: FontTag, value: u32) -> Self {
        FontFeature { tag, value }
    }

    /// The feature turned on: value 1.
    /// ```
    /// use syrp_text::{FontFeature, FontTag};
    /// assert_eq!(FontFeature::on(FontTag::new(b"smcp")).value(), 1);
    /// ```
    #[doc(alias = "featureEnabled")]
    pub const fn on(tag: FontTag) -> Self {
        Self::new(tag, 1)
    }

    /// The feature turned off: value 0.
    /// ```
    /// use syrp_text::{FontFeature, FontTag};
    /// assert_eq!(FontFeature::off(FontTag::new(b"liga")).value(), 0);
    /// ```
    #[doc(alias = "featureDisabled")]
    pub const fn off(tag: FontTag) -> Self {
        Self::new(tag, 0)
    }

    /// The feature.
    /// ```
    /// use syrp_text::{FontFeature, FontTag};
    /// let tag = FontTag::new(b"calt");
    /// assert_eq!(FontFeature::off(tag).tag(), tag);
    /// ```
    pub const fn tag(self) -> FontTag {
        self.tag
    }

    /// The value.
    /// ```
    /// use syrp_text::{FontFeature, FontTag};
    /// assert_eq!(FontFeature::new(FontTag::new(b"salt"), 2).value(), 2);
    /// ```
    pub const fn value(self) -> u32 {
        self.value
    }
}
