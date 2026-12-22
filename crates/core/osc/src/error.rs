// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The crate's error type and its `SYRP-OSC-*` codes (catalogued in `errors/osc.toml`).

use std::borrow::Cow;
use std::fmt;

use syrp_error::{Diagnostic, ErrorCode};

/// Everything that can fail in this crate. Each variant has a stable code.
///
/// ```
/// use syrp_osc::{Diagnostic, OscAddress};
/// let err = OscAddress::new("no-slash").unwrap_err();
/// assert_eq!(err.code().as_str(), "SYRP-OSC-0001");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum OscError {
    /// SYRP-OSC-0001: text is not a valid OSC address.
    #[non_exhaustive]
    InvalidAddress {
        /// The text that was rejected.
        input: String,
        /// What was wrong with it.
        reason: &'static str,
    },
    /// SYRP-OSC-0002: text is not a valid OSC address pattern.
    #[non_exhaustive]
    InvalidPattern {
        /// The text that was rejected.
        input: String,
        /// What was wrong with it.
        reason: &'static str,
    },
}

impl Diagnostic for OscError {
    fn code(&self) -> ErrorCode {
        const INVALID_ADDRESS: ErrorCode = ErrorCode::new("SYRP-OSC-0001");
        const INVALID_PATTERN: ErrorCode = ErrorCode::new("SYRP-OSC-0002");
        match self {
            Self::InvalidAddress { .. } => INVALID_ADDRESS,
            Self::InvalidPattern { .. } => INVALID_PATTERN,
        }
    }

    fn hint(&self) -> Option<Cow<'static, str>> {
        Some(Cow::Borrowed(match self {
            Self::InvalidAddress { .. } => {
                "start with `/` and use printable ASCII without space # * , ? [ ] { }"
            }
            Self::InvalidPattern { .. } => {
                "start with `/`, close every [ and {, and put commas only inside {}"
            }
        }))
    }
}

impl fmt::Display for OscError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidAddress { input, reason } => {
                write!(f, "invalid OSC address {input:?}: {reason}")
            }
            Self::InvalidPattern { input, reason } => {
                write!(f, "invalid OSC address pattern {input:?}: {reason}")
            }
        }
    }
}

impl std::error::Error for OscError {}
