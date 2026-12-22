// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! OpenType tags.

use std::fmt;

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
