//! [`XmlAttribute`] and the attribute methods of [`XmlElement`].

use super::{XmlElement, check_juce_name, check_name};
use crate::VarError;
use crate::convert::{text_as_bool, text_as_f64, text_as_i32};

/// One `name="value"` attribute of an [`XmlElement`]. The name is a valid XML name, or a JUCE
/// name where the caller asked for those (see [`XmlElement`]); the value is any text (entities already decoded).
///
/// ```
/// use syrp_var::xml::XmlElement;
/// let mut e = XmlElement::new("a")?;
/// e.set_attribute("x", "1")?;
/// let attribute = e.attributes().next().unwrap();
/// assert_eq!((attribute.name(), attribute.value()), ("x", "1"));
/// # Ok::<(), syrp_var::VarError>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlAttribute {
    name: String,
    value: String,
}

impl XmlAttribute {
    /// Makes an attribute whose name the caller has already checked.
    pub(crate) fn with_valid_name(name: String, value: String) -> Self {
        Self { name, value }
    }

    /// The attribute name.
    ///
    /// ```
    /// use syrp_var::xml::XmlElement;
    /// let mut e = XmlElement::new("a")?;
    /// e.set_attribute("gain", 1)?;
    /// assert_eq!(e.attributes().next().unwrap().name(), "gain");
    /// # Ok::<(), syrp_var::VarError>(())
    /// ```
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The attribute value as text.
    ///
    /// ```
    /// use syrp_var::xml::XmlElement;
    /// let mut e = XmlElement::new("a")?;
    /// e.set_attribute("gain", 1)?;
    /// assert_eq!(e.attributes().next().unwrap().value(), "1");
    /// # Ok::<(), syrp_var::VarError>(())
    /// ```
    #[must_use]
    pub fn value(&self) -> &str {
        &self.value
    }
}

/// A value [`XmlElement::set_attribute`] can store, converted to its text form.
///
/// Integers are written in decimal, `bool` as `"1"` or `"0"`, and `f64` in the shortest text
/// that reads back to the same value (Rust's `Display`, so `2.0` is `"2"` and `0.1` is
/// `"0.1"`). These match [`Var::to_text`](crate::Var::to_text). Infinities and NaN are written
/// as `inf`, `-inf` and `NaN`, which [`XmlElement::double_attribute`] reads as 0 (Syrp's
/// choice).
///
/// ```
/// use syrp_var::xml::IntoAttributeValue;
/// assert_eq!(0.1.into_attribute_value(), "0.1");
/// assert_eq!(true.into_attribute_value(), "1");
/// assert_eq!((-7_i64).into_attribute_value(), "-7");
/// ```
pub trait IntoAttributeValue {
    /// Converts to the attribute text.
    fn into_attribute_value(self) -> String;
}

impl IntoAttributeValue for &str {
    fn into_attribute_value(self) -> String {
        self.to_owned()
    }
}

impl IntoAttributeValue for String {
    fn into_attribute_value(self) -> String {
        self
    }
}

impl IntoAttributeValue for &String {
    fn into_attribute_value(self) -> String {
        self.clone()
    }
}

impl IntoAttributeValue for i32 {
    fn into_attribute_value(self) -> String {
        self.to_string()
    }
}

impl IntoAttributeValue for i64 {
    fn into_attribute_value(self) -> String {
        self.to_string()
    }
}

impl IntoAttributeValue for f64 {
    fn into_attribute_value(self) -> String {
        self.to_string()
    }
}

impl IntoAttributeValue for bool {
    fn into_attribute_value(self) -> String {
        if self { "1" } else { "0" }.to_owned()
    }
}

/// Unicode case-insensitive comparison without allocating.
fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.chars()
        .flat_map(char::to_lowercase)
        .eq(b.chars().flat_map(char::to_lowercase))
}

/// Attribute access. Names are case-sensitive and may be given as `&str`, `String` or
/// [`Identifier`](crate::Identifier). The numeric and boolean readers use the text conversions
/// of [`Var`](crate::Var) (see the crate's conversion table), so `"12px"` reads as 12 and
/// `" TRUE "` as `true`.
impl XmlElement {
    /// Sets an attribute. Replacing one keeps its position; a new one is appended.
    ///
    /// # Errors
    /// `SYRP-VAR-0004` when there is no attribute `name` yet and it is not a valid XML name;
    /// nothing changes. An attribute that a lenient read or
    /// [`set_attribute_lenient`](XmlElement::set_attribute_lenient) added can be replaced here.
    ///
    /// ```
    /// use syrp_var::{Identifier, xml::XmlElement};
    /// let mut e = XmlElement::new("a")?;
    /// e.set_attribute("x", 1)?;
    /// e.set_attribute(Identifier::new("y"), 2.5)?;
    /// e.set_attribute("x", "one")?;
    /// let names: Vec<&str> = e.attributes().map(|a| a.name()).collect();
    /// assert_eq!(names, ["x", "y"]);
    /// assert_eq!(e.string_attribute("x"), Some("one"));
    /// assert!(e.set_attribute("bad name", 0).is_err());
    /// # Ok::<(), syrp_var::VarError>(())
    /// ```
    #[doc(alias = "setAttribute")]
    pub fn set_attribute(
        &mut self,
        name: impl AsRef<str>,
        value: impl IntoAttributeValue,
    ) -> Result<(), VarError> {
        self.put_attribute(name.as_ref(), value, check_name)
    }

    /// [`set_attribute`](XmlElement::set_attribute) for JUCE's names, which may start with a
    /// digit or `-` (see [`is_valid_juce_xml_name`](super::is_valid_juce_xml_name)).
    ///
    /// # Errors
    /// `SYRP-VAR-0004` when `name` is not a name even under that rule; nothing changes.
    ///
    /// ```
    /// use syrp_var::xml::XmlElement;
    /// let mut e = XmlElement::new("a")?;
    /// e.set_attribute_lenient("2nd", "x")?;
    /// assert_eq!(e.string_attribute("2nd"), Some("x"));
    /// assert!(e.set_attribute_lenient("2 nd", "x").is_err());
    /// # Ok::<(), syrp_var::VarError>(())
    /// ```
    pub fn set_attribute_lenient(
        &mut self,
        name: impl AsRef<str>,
        value: impl IntoAttributeValue,
    ) -> Result<(), VarError> {
        self.put_attribute(name.as_ref(), value, check_juce_name)
    }

    /// Replaces the attribute `name`, or appends it if `check` allows the name.
    fn put_attribute(
        &mut self,
        name: &str,
        value: impl IntoAttributeValue,
        check: fn(&str) -> Result<(), VarError>,
    ) -> Result<(), VarError> {
        match self.attributes.iter_mut().find(|a| a.name == name) {
            Some(existing) => existing.value = value.into_attribute_value(),
            None => {
                check(name)?;
                let value = value.into_attribute_value();
                self.attributes
                    .push(XmlAttribute::with_valid_name(name.to_owned(), value));
            }
        }
        Ok(())
    }

    /// Returns whether the attribute exists.
    ///
    /// ```
    /// use syrp_var::xml::XmlElement;
    /// let mut e = XmlElement::new("a")?;
    /// e.set_attribute("x", "")?;
    /// assert!(e.has_attribute("x"));
    /// assert!(!e.has_attribute("X"));
    /// # Ok::<(), syrp_var::VarError>(())
    /// ```
    #[doc(alias = "hasAttribute")]
    #[must_use]
    pub fn has_attribute(&self, name: impl AsRef<str>) -> bool {
        self.string_attribute(name).is_some()
    }

    /// The attribute's text, or `None` when it is missing.
    ///
    /// ```
    /// use syrp_var::xml::XmlElement;
    /// let mut e = XmlElement::new("a")?;
    /// e.set_attribute("x", "v")?;
    /// assert_eq!(e.string_attribute("x"), Some("v"));
    /// assert_eq!(e.string_attribute("y"), None);
    /// # Ok::<(), syrp_var::VarError>(())
    /// ```
    #[doc(alias = "getStringAttribute")]
    #[must_use]
    pub fn string_attribute(&self, name: impl AsRef<str>) -> Option<&str> {
        let name = name.as_ref();
        self.attributes
            .iter()
            .find(|a| a.name == name)
            .map(|a| a.value.as_str())
    }

    /// The attribute's text, or `default` when it is missing.
    ///
    /// ```
    /// use syrp_var::xml::XmlElement;
    /// let e = XmlElement::new("a")?;
    /// assert_eq!(e.string_attribute_or("x", "none"), "none");
    /// # Ok::<(), syrp_var::VarError>(())
    /// ```
    #[doc(alias = "getStringAttribute")]
    #[must_use]
    pub fn string_attribute_or<'a>(&'a self, name: impl AsRef<str>, default: &'a str) -> &'a str {
        self.string_attribute(name).unwrap_or(default)
    }

    /// The attribute read as `i32` (its leading integer, clamped), or `default` when missing.
    ///
    /// ```
    /// use syrp_var::xml::XmlElement;
    /// let mut e = XmlElement::new("a")?;
    /// e.set_attribute("w", " 12px")?;
    /// assert_eq!(e.int_attribute("w", 0), 12);
    /// assert_eq!(e.int_attribute("h", -1), -1);
    /// # Ok::<(), syrp_var::VarError>(())
    /// ```
    #[doc(alias = "getIntAttribute")]
    #[must_use]
    pub fn int_attribute(&self, name: impl AsRef<str>, default: i32) -> i32 {
        self.string_attribute(name).map_or(default, text_as_i32)
    }

    /// The attribute read as `f64` (its leading number), or `default` when missing.
    ///
    /// ```
    /// use syrp_var::xml::XmlElement;
    /// let mut e = XmlElement::new("a")?;
    /// e.set_attribute("g", 0.1)?;
    /// assert_eq!(e.double_attribute("g", 1.0), 0.1);
    /// assert_eq!(e.double_attribute("h", 1.0), 1.0);
    /// # Ok::<(), syrp_var::VarError>(())
    /// ```
    #[doc(alias = "getDoubleAttribute")]
    #[must_use]
    pub fn double_attribute(&self, name: impl AsRef<str>, default: f64) -> f64 {
        self.string_attribute(name).map_or(default, text_as_f64)
    }

    /// The attribute read as `bool` (`"true"` in any case, or a non-zero leading number), or
    /// `default` when missing.
    ///
    /// ```
    /// use syrp_var::xml::XmlElement;
    /// let mut e = XmlElement::new("a")?;
    /// e.set_attribute("on", "True")?;
    /// e.set_attribute("off", "0")?;
    /// assert!(e.bool_attribute("on", false));
    /// assert!(!e.bool_attribute("off", true));
    /// assert!(e.bool_attribute("missing", true));
    /// # Ok::<(), syrp_var::VarError>(())
    /// ```
    #[doc(alias = "getBoolAttribute")]
    #[must_use]
    pub fn bool_attribute(&self, name: impl AsRef<str>, default: bool) -> bool {
        self.string_attribute(name).map_or(default, text_as_bool)
    }

    /// Returns whether the attribute exists and its text equals `value`, optionally ignoring
    /// case (Unicode lower-casing).
    ///
    /// ```
    /// use syrp_var::xml::XmlElement;
    /// let mut e = XmlElement::new("a")?;
    /// e.set_attribute("mode", "Stereo")?;
    /// assert!(e.compare_attribute("mode", "stereo", true));
    /// assert!(!e.compare_attribute("mode", "stereo", false));
    /// assert!(!e.compare_attribute("missing", "", true));
    /// # Ok::<(), syrp_var::VarError>(())
    /// ```
    #[doc(alias = "compareAttribute")]
    #[must_use]
    pub fn compare_attribute(&self, name: impl AsRef<str>, value: &str, ignore_case: bool) -> bool {
        self.string_attribute(name).is_some_and(|text| {
            if ignore_case {
                eq_ignore_case(text, value)
            } else {
                text == value
            }
        })
    }

    /// Removes the attribute and returns whether it existed. The others keep their order.
    ///
    /// ```
    /// use syrp_var::xml::XmlElement;
    /// let mut e = XmlElement::new("a")?;
    /// e.set_attribute("x", 1)?;
    /// assert!(e.remove_attribute("x"));
    /// assert!(!e.remove_attribute("x"));
    /// # Ok::<(), syrp_var::VarError>(())
    /// ```
    #[doc(alias = "removeAttribute")]
    pub fn remove_attribute(&mut self, name: impl AsRef<str>) -> bool {
        let name = name.as_ref();
        let position = self.attributes.iter().position(|a| a.name == name);
        position.map(|i| self.attributes.remove(i)).is_some()
    }

    /// Removes every attribute.
    ///
    /// ```
    /// use syrp_var::xml::XmlElement;
    /// let mut e = XmlElement::new("a")?;
    /// e.set_attribute("x", 1)?;
    /// e.remove_all_attributes();
    /// assert_eq!(e.num_attributes(), 0);
    /// # Ok::<(), syrp_var::VarError>(())
    /// ```
    #[doc(alias = "removeAllAttributes")]
    pub fn remove_all_attributes(&mut self) {
        self.attributes.clear();
    }

    /// The number of attributes.
    ///
    /// ```
    /// use syrp_var::xml::XmlElement;
    /// let mut e = XmlElement::new("a")?;
    /// e.set_attribute("x", 1)?;
    /// assert_eq!(e.num_attributes(), 1);
    /// # Ok::<(), syrp_var::VarError>(())
    /// ```
    #[doc(alias = "getNumAttributes")]
    #[must_use]
    pub fn num_attributes(&self) -> usize {
        self.attributes.len()
    }

    /// The name of the attribute at `index`, or `None` past the end.
    ///
    /// ```
    /// use syrp_var::xml::XmlElement;
    /// let mut e = XmlElement::new("a")?;
    /// e.set_attribute("x", 1)?;
    /// assert_eq!(e.attribute_name(0), Some("x"));
    /// assert_eq!(e.attribute_name(1), None);
    /// # Ok::<(), syrp_var::VarError>(())
    /// ```
    #[doc(alias = "getAttributeName")]
    #[must_use]
    pub fn attribute_name(&self, index: usize) -> Option<&str> {
        self.attributes.get(index).map(XmlAttribute::name)
    }

    /// The value of the attribute at `index`, or `None` past the end.
    ///
    /// ```
    /// use syrp_var::xml::XmlElement;
    /// let mut e = XmlElement::new("a")?;
    /// e.set_attribute("x", 1)?;
    /// assert_eq!(e.attribute_value(0), Some("1"));
    /// # Ok::<(), syrp_var::VarError>(())
    /// ```
    #[doc(alias = "getAttributeValue")]
    #[must_use]
    pub fn attribute_value(&self, index: usize) -> Option<&str> {
        self.attributes.get(index).map(XmlAttribute::value)
    }

    /// The attributes in order.
    ///
    /// ```
    /// use syrp_var::xml::XmlElement;
    /// let mut e = XmlElement::new("a")?;
    /// e.set_attribute("x", 1)?;
    /// e.set_attribute("y", 2)?;
    /// let pairs: Vec<(&str, &str)> = e.attributes().map(|a| (a.name(), a.value())).collect();
    /// assert_eq!(pairs, [("x", "1"), ("y", "2")]);
    /// # Ok::<(), syrp_var::VarError>(())
    /// ```
    #[doc(alias = "getAttributeIterator")]
    pub fn attributes(&self) -> std::slice::Iter<'_, XmlAttribute> {
        self.attributes.iter()
    }

    /// Attribute comparison for [`XmlElement::is_equivalent_to`].
    pub(super) fn same_attributes(&self, other: &XmlElement, ignore_order: bool) -> bool {
        if self.attributes.len() != other.attributes.len() {
            return false;
        }
        if ignore_order {
            self.attributes
                .iter()
                .all(|a| other.string_attribute(&a.name) == Some(a.value.as_str()))
        } else {
            self.attributes == other.attributes
        }
    }
}
