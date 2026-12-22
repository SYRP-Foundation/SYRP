// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The crate's error type and its `SYRP-PLUGIN-01xx` codes (catalogued in `errors/plugin.toml`).

use std::borrow::Cow;
use std::fmt;

use syrp_error::{Diagnostic, ErrorCode};

/// Everything that can fail in this crate. Each variant has a stable code.
///
/// ```
/// use syrp_plugin_api::{PluginDescriptor, PluginFormat};
/// use syrp_plugin_list::{Diagnostic, PluginDescription, PluginListError};
/// let d = PluginDescriptor::new("Gain", "Example", (1, 0, 0));
/// let err = PluginDescription::from_descriptor(&d, PluginFormat::Clap).unwrap_err();
/// assert_eq!(err.code().as_str(), "SYRP-PLUGIN-0100");
/// assert!(matches!(err, PluginListError::NoIdForFormat { format: "CLAP", .. }));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PluginListError {
    /// SYRP-PLUGIN-0101: a required attribute is missing from a plugin's XML.
    #[non_exhaustive]
    MissingAttribute {
        /// The name of the missing attribute.
        attribute: &'static str,
    },
    /// SYRP-PLUGIN-0102: an attribute's text is not a valid value.
    #[non_exhaustive]
    InvalidAttribute {
        /// The name of the attribute.
        attribute: &'static str,
        /// The text found.
        value: String,
    },
    /// SYRP-PLUGIN-0103: the XML element has the wrong tag name.
    #[non_exhaustive]
    UnexpectedElement {
        /// The tag name that was expected.
        expected: &'static str,
        /// The tag name found.
        found: String,
    },
    /// SYRP-PLUGIN-0104: a format could not read the plugins in a file.
    #[non_exhaustive]
    ScanFailed {
        /// The file or identifier being scanned.
        file: String,
        /// Why it failed, in the format's words.
        message: String,
    },
    /// SYRP-PLUGIN-0100: a `PluginDescriptor` has no id in the requested format.
    #[non_exhaustive]
    NoIdForFormat {
        /// The name of the format asked for.
        format: &'static str,
    },
}

impl Diagnostic for PluginListError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::NoIdForFormat { .. } => "SYRP-PLUGIN-0100",
            Self::ScanFailed { .. } => "SYRP-PLUGIN-0104",
            Self::MissingAttribute { .. } => "SYRP-PLUGIN-0101",
            Self::InvalidAttribute { .. } => "SYRP-PLUGIN-0102",
            Self::UnexpectedElement { .. } => "SYRP-PLUGIN-0103",
        })
    }

    fn hint(&self) -> Option<Cow<'static, str>> {
        Some(match self {
            Self::NoIdForFormat { .. } => "add the id with PluginDescriptor::with_id".into(),
            Self::ScanFailed { .. } => {
                "blacklist the file with KnownPluginList::add_to_blacklist to skip it".into()
            }
            Self::MissingAttribute { .. } => {
                "write the attribute, or rescan the plugin to get a fresh description".into()
            }
            Self::InvalidAttribute { .. } => {
                "numbers are decimal, ids and unique ids are hexadecimal, flags are 0 or 1".into()
            }
            Self::UnexpectedElement { .. } => "pass the element that to_xml produced".into(),
        })
    }
}

impl fmt::Display for PluginListError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        match self {
            Self::NoIdForFormat { format } => {
                write!(
                    f,
                    "{code}: the descriptor has no id for the {format} format"
                )
            }
            Self::ScanFailed { file, message } => {
                write!(f, "{code}: scanning {file:?} failed: {message}")
            }
            Self::MissingAttribute { attribute } => {
                write!(
                    f,
                    "{code}: the plugin element has no {attribute:?} attribute"
                )
            }
            Self::InvalidAttribute { attribute, value } => {
                write!(
                    f,
                    "{code}: {value:?} is not a valid value for {attribute:?}"
                )
            }
            Self::UnexpectedElement { expected, found } => {
                write!(
                    f,
                    "{code}: expected a <{expected}> element but found <{found}>"
                )
            }
        }
    }
}

impl std::error::Error for PluginListError {}
