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
    /// Audio was passed to a runtime that is not prepared (`SYRP-PROCESSOR-0003`).
    NotPrepared,
    /// The block's sample type is not the prepared precision (`SYRP-PROCESSOR-0004`).
    PrecisionMismatch,
    /// The block has fewer channels than the bus layout needs (`SYRP-PROCESSOR-0005`).
    TooFewChannels,
    /// A block above the prepared size carries more events than can be split
    /// (`SYRP-PROCESSOR-0006`).
    TooManyEvents,
    /// Memory for processing could not be allocated (`SYRP-PROCESSOR-0007`).
    OutOfMemory,
    /// A parameter group's id is empty or already used (`SYRP-PROCESSOR-0008`).
    InvalidGroupId,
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
            ProcessorError::NotPrepared => "the processor is not prepared",
            ProcessorError::PrecisionMismatch => {
                "the block's sample type is not the prepared precision"
            }
            ProcessorError::TooFewChannels => {
                "the block has fewer channels than the bus layout needs"
            }
            ProcessorError::TooManyEvents => {
                "a block above the prepared size carries too many events to split"
            }
            ProcessorError::OutOfMemory => "out of memory while preparing the processor",
            ProcessorError::InvalidGroupId => "a parameter group id is empty or already used",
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
            ProcessorError::NotPrepared => "SYRP-PROCESSOR-0003",
            ProcessorError::PrecisionMismatch => "SYRP-PROCESSOR-0004",
            ProcessorError::TooFewChannels => "SYRP-PROCESSOR-0005",
            ProcessorError::TooManyEvents => "SYRP-PROCESSOR-0006",
            ProcessorError::OutOfMemory => "SYRP-PROCESSOR-0007",
            ProcessorError::InvalidGroupId => "SYRP-PROCESSOR-0008",
            ProcessorError::Plugin(inner) => return inner.code(),
        })
    }
}

impl From<PluginError> for ProcessorError {
    fn from(error: PluginError) -> Self {
        ProcessorError::Plugin(error)
    }
}

/// For `?` inside [`register_params`](syrp_plugin_api::Processor::register_params), which can
/// only return contract errors. A wrapped error is unwrapped; any other becomes
/// [`PluginError::InvalidParamSpec`], the only one that can come up there being
/// [`InvalidGroupId`](ProcessorError::InvalidGroupId).
impl From<ProcessorError> for PluginError {
    fn from(error: ProcessorError) -> Self {
        match error {
            ProcessorError::Plugin(inner) => inner,
            _ => PluginError::InvalidParamSpec,
        }
    }
}
