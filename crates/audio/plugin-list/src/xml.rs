// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The XML form of a [`PluginDescription`].

use syrp_sys::Time;
use syrp_var::XmlElement;

use crate::{PluginDescription, PluginListError};

/// The tag name of a description's element.
pub(crate) const PLUGIN_TAG: &str = "PLUGIN";

fn required<'a>(xml: &'a XmlElement, attribute: &'static str) -> Result<&'a str, PluginListError> {
    xml.string_attribute(attribute)
        .ok_or(PluginListError::MissingAttribute { attribute })
}

fn invalid(attribute: &'static str, value: &str) -> PluginListError {
    PluginListError::InvalidAttribute {
        attribute,
        value: value.to_owned(),
    }
}

fn optional<T>(
    xml: &XmlElement,
    attribute: &'static str,
    parse: impl Fn(&str) -> Option<T>,
) -> Result<Option<T>, PluginListError> {
    match xml.string_attribute(attribute) {
        None => Ok(None),
        Some(text) => parse(text)
            .map(Some)
            .ok_or_else(|| invalid(attribute, text)),
    }
}

fn flag(text: &str) -> Option<bool> {
    match text {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

fn hex(text: &str) -> Option<u32> {
    let ok = !text.is_empty() && text.len() <= 8 && text.bytes().all(|b| b.is_ascii_hexdigit());
    ok.then(|| u32::from_str_radix(text, 16).ok()).flatten()
}

fn count(text: &str) -> Option<u32> {
    let ok = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    ok.then(|| text.parse().ok()).flatten()
}

impl PluginDescription {
    /// The description as an XML element, tag `PLUGIN`, for saving in a list.
    ///
    /// Syrp's own attribute names: `name`, `descriptiveName`, `format`, `category`,
    /// `manufacturer`, `version`, `file`, `fileTime` and `infoTime` (milliseconds since 1970,
    /// decimal), `uid` and `deprecatedUid` (hexadecimal, up to 8 digits), `numInputs` and
    /// `numOutputs` (decimal), and the flags `isInstrument`, `isShell` and `hasARA` (`1` or `0`).
    /// All are always written, in that order. Times round-trip to the millisecond.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// let d = PluginDescription::new("Gain", "VST3", "/p/gain.vst3").with_uid(255);
    /// let xml = d.to_xml();
    /// assert_eq!(xml.tag_name(), "PLUGIN");
    /// assert_eq!(xml.string_attribute("uid"), Some("000000ff"));
    /// ```
    #[must_use]
    pub fn to_xml(&self) -> XmlElement {
        let mut xml = XmlElement::new(PLUGIN_TAG).expect("PLUGIN is a valid tag name");
        let bit = |b: bool| if b { "1" } else { "0" };
        let attributes: [(&str, String); 16] = [
            ("name", self.name().to_owned()),
            ("descriptiveName", self.descriptive_name().to_owned()),
            ("format", self.format_name().to_owned()),
            ("category", self.category().to_owned()),
            ("manufacturer", self.manufacturer().to_owned()),
            ("version", self.version().to_owned()),
            ("file", self.file_or_identifier().to_owned()),
            (
                "fileTime",
                self.last_file_modification_time().to_millis().to_string(),
            ),
            (
                "infoTime",
                self.last_info_update_time().to_millis().to_string(),
            ),
            ("uid", format!("{:08x}", self.uid())),
            ("deprecatedUid", format!("{:08x}", self.deprecated_uid())),
            ("isInstrument", bit(self.is_instrument()).to_owned()),
            ("numInputs", self.num_input_channels().to_string()),
            ("numOutputs", self.num_output_channels().to_string()),
            ("isShell", bit(self.has_shared_container()).to_owned()),
            ("hasARA", bit(self.has_ara_extension()).to_owned()),
        ];
        for (name, value) in attributes {
            xml.set_attribute(name, value)
                .expect("attribute names are valid XML names");
        }
        xml
    }

    /// Reads a description from the element [`to_xml`](Self::to_xml) writes.
    ///
    /// `name`, `format` and `file` are required and a missing one fails with
    /// [`PluginListError::MissingAttribute`]; every other attribute is optional and defaults to
    /// empty, zero or false. A present attribute that does not parse fails with
    /// [`PluginListError::InvalidAttribute`], and a tag other than `PLUGIN` with
    /// [`PluginListError::UnexpectedElement`]. Unknown attributes are ignored, so a newer
    /// writer's extra attributes do not break an older reader.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// let mut xml = syrp_var::XmlElement::new("PLUGIN")?;
    /// xml.set_attribute("name", "Gain")?;
    /// xml.set_attribute("format", "CLAP")?;
    /// xml.set_attribute("file", "com.example.gain")?;
    /// xml.set_attribute("somethingNew", "ignored")?;
    /// let d = PluginDescription::from_xml(&xml)?;
    /// assert_eq!((d.name(), d.uid(), d.is_instrument()), ("Gain", 0, false));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn from_xml(xml: &XmlElement) -> Result<Self, PluginListError> {
        if !xml.has_tag_name(PLUGIN_TAG) {
            return Err(PluginListError::UnexpectedElement {
                expected: PLUGIN_TAG,
                found: xml.tag_name().to_owned(),
            });
        }
        let text = |attribute: &'static str| xml.string_attribute_or(attribute, "").to_owned();
        let millis = |s: &str| s.parse::<i64>().ok().map(Time::from_millis);
        let mut d = Self::new(
            required(xml, "name")?,
            required(xml, "format")?,
            required(xml, "file")?,
        )
        .with_descriptive_name(text("descriptiveName"))
        .with_category(text("category"))
        .with_manufacturer(text("manufacturer"))
        .with_version(text("version"));
        if let Some(t) = optional(xml, "fileTime", millis)? {
            d = d.with_last_file_modification_time(t);
        }
        if let Some(t) = optional(xml, "infoTime", millis)? {
            d = d.with_last_info_update_time(t);
        }
        let inputs = optional(xml, "numInputs", count)?.unwrap_or(0);
        let outputs = optional(xml, "numOutputs", count)?.unwrap_or(0);
        Ok(d.with_uid(optional(xml, "uid", hex)?.unwrap_or(0))
            .with_deprecated_uid(optional(xml, "deprecatedUid", hex)?.unwrap_or(0))
            .with_instrument(optional(xml, "isInstrument", flag)?.unwrap_or(false))
            .with_channels(inputs, outputs)
            .with_shared_container(optional(xml, "isShell", flag)?.unwrap_or(false))
            .with_ara_extension(optional(xml, "hasARA", flag)?.unwrap_or(false)))
    }
}
