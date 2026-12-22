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
        })
    }

    fn hint(&self) -> Option<Cow<'static, str>> {
        Some(match self {
            Self::NoIdForFormat { .. } => "add the id with PluginDescriptor::with_id".into(),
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
        }
    }
}

impl std::error::Error for PluginListError {}
