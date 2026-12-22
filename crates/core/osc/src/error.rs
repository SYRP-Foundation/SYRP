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
    /// SYRP-OSC-0003: received bytes are not a well-formed OSC packet (JUCE's
    /// `OSCFormatError`).
    #[doc(alias = "OSCFormatError")]
    #[non_exhaustive]
    Format {
        /// The byte offset, from the start of the packet, where decoding stopped.
        offset: usize,
        /// What was wrong there.
        reason: &'static str,
    },
    /// SYRP-OSC-0004: a value has no OSC wire form.
    #[non_exhaustive]
    Encode {
        /// Why it cannot be encoded.
        reason: &'static str,
    },
    /// SYRP-OSC-0005: memory for a packet could not be reserved.
    OutOfMemory,
}

impl Diagnostic for OscError {
    fn code(&self) -> ErrorCode {
        const INVALID_ADDRESS: ErrorCode = ErrorCode::new("SYRP-OSC-0001");
        const INVALID_PATTERN: ErrorCode = ErrorCode::new("SYRP-OSC-0002");
        const FORMAT: ErrorCode = ErrorCode::new("SYRP-OSC-0003");
        const ENCODE: ErrorCode = ErrorCode::new("SYRP-OSC-0004");
        const OUT_OF_MEMORY: ErrorCode = ErrorCode::new("SYRP-OSC-0005");
        match self {
            Self::InvalidAddress { .. } => INVALID_ADDRESS,
            Self::InvalidPattern { .. } => INVALID_PATTERN,
            Self::Format { .. } => FORMAT,
            Self::Encode { .. } => ENCODE,
            Self::OutOfMemory => OUT_OF_MEMORY,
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
            Self::Format { .. } => "check that the sender speaks OSC 1.0 over UDP",
            Self::Encode { .. } => "remove NUL characters and keep bundles shallow",
            Self::OutOfMemory => "send smaller packets or free memory",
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
            Self::Format { offset, reason } => {
                write!(f, "malformed OSC packet at byte {offset}: {reason}")
            }
            Self::Encode { reason } => write!(f, "cannot encode OSC packet: {reason}"),
            Self::OutOfMemory => f.write_str("out of memory while handling an OSC packet"),
        }
    }
}

impl std::error::Error for OscError {}
