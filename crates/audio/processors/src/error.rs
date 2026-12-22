// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ProcessorError`], catalogued in `errors/processor.toml`.

use std::fmt;

use syrp_error::{Diagnostic, ErrorCode};
use syrp_plugin_api::PluginError;

/// Errors from the processor runtime.
///
/// A failure reported by the processor or by the plugin contract is wrapped in
/// [`Plugin`](Self::Plugin) and keeps its own `SYRP-PLUGIN` code.
/// ```
/// use syrp_error::Diagnostic;
/// use syrp_plugin_api::PluginError;
/// use syrp_processors::ProcessorError;
/// assert_eq!(ProcessorError::LayoutRejected.code().as_str(), "SYRP-PROCESSOR-0002");
/// let wrapped = ProcessorError::from(PluginError::PrepareFailed);
/// assert_eq!(wrapped.code(), PluginError::PrepareFailed.code());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ProcessorError {
    /// The bus layout cannot change while the processor is prepared (`SYRP-PROCESSOR-0001`).
    LayoutWhilePrepared,
    /// The processor accepts neither the requested layout nor an alternative
    /// (`SYRP-PROCESSOR-0002`).
    LayoutRejected,
    /// The processor or the plugin contract failed; the code is the inner error's.
    Plugin(PluginError),
}

impl fmt::Display for ProcessorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ProcessorError::LayoutWhilePrepared => {
                "the bus layout cannot change while the processor is prepared"
            }
            ProcessorError::LayoutRejected => "the processor does not support the bus layout",
            ProcessorError::Plugin(inner) => return inner.fmt(f),
        })
    }
}

impl std::error::Error for ProcessorError {}

impl Diagnostic for ProcessorError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            ProcessorError::LayoutWhilePrepared => "SYRP-PROCESSOR-0001",
            ProcessorError::LayoutRejected => "SYRP-PROCESSOR-0002",
            ProcessorError::Plugin(inner) => return inner.code(),
        })
    }
}

impl From<PluginError> for ProcessorError {
    fn from(error: PluginError) -> Self {
        ProcessorError::Plugin(error)
    }
}
