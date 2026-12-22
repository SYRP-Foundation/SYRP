// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The crate's error type and its `SYRP-OSC-*` codes (catalogued in `errors/osc.toml`).

use std::borrow::Cow;
use std::fmt;

use syrp_error::{Diagnostic, ErrorCode};
use syrp_net::NetError;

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
    /// SYRP-OSC-0006: the encoded packet does not fit in one datagram.
    #[non_exhaustive]
    PacketTooLarge {
        /// The encoded size in bytes.
        size: usize,
    },
    /// SYRP-OSC-0007: a socket operation failed.
    Network(NetError),
    /// SYRP-OSC-0008: the sender has no target, or the receiver's socket is not bound.
    NotConnected,
    /// SYRP-OSC-0009: a host has no IPv4 address.
    #[non_exhaustive]
    UnknownHost {
        /// The host that was looked up.
        host: String,
    },
    /// SYRP-OSC-0010: the receiver thread could not be started.
    #[non_exhaustive]
    Thread {
        /// The kind of I/O failure.
        kind: std::io::ErrorKind,
    },
}

impl From<NetError> for OscError {
    fn from(error: NetError) -> Self {
        Self::Network(error)
    }
}

impl Diagnostic for OscError {
    fn code(&self) -> ErrorCode {
        const INVALID_ADDRESS: ErrorCode = ErrorCode::new("SYRP-OSC-0001");
        const INVALID_PATTERN: ErrorCode = ErrorCode::new("SYRP-OSC-0002");
        const FORMAT: ErrorCode = ErrorCode::new("SYRP-OSC-0003");
        const ENCODE: ErrorCode = ErrorCode::new("SYRP-OSC-0004");
        const OUT_OF_MEMORY: ErrorCode = ErrorCode::new("SYRP-OSC-0005");
        const TOO_LARGE: ErrorCode = ErrorCode::new("SYRP-OSC-0006");
        const NETWORK: ErrorCode = ErrorCode::new("SYRP-OSC-0007");
        const NOT_CONNECTED: ErrorCode = ErrorCode::new("SYRP-OSC-0008");
        const UNKNOWN_HOST: ErrorCode = ErrorCode::new("SYRP-OSC-0009");
        const THREAD: ErrorCode = ErrorCode::new("SYRP-OSC-0010");
        match self {
            Self::PacketTooLarge { .. } => TOO_LARGE,
            Self::Network(_) => NETWORK,
            Self::NotConnected => NOT_CONNECTED,
            Self::UnknownHost { .. } => UNKNOWN_HOST,
            Self::Thread { .. } => THREAD,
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
            Self::PacketTooLarge { .. } => "split the data over several packets",
            Self::Network(_) => "check the address and port; the SYRP-NET error says more",
            Self::NotConnected => "call connect, or bind the socket first",
            Self::UnknownHost { .. } => "check the host name, or pass an IPv4 address",
            Self::Thread { .. } => "the process is out of threads or memory",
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
            Self::PacketTooLarge { size } => {
                write!(f, "OSC packet of {size} bytes does not fit in one datagram")
            }
            Self::Network(error) => write!(f, "OSC socket operation failed: {error}"),
            Self::NotConnected => f.write_str("the OSC socket is not connected"),
            Self::UnknownHost { host } => write!(f, "host {host:?} has no IPv4 address"),
            Self::Thread { kind } => write!(f, "cannot start the OSC receiver thread: {kind}"),
        }
    }
}

impl std::error::Error for OscError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Network(error) => Some(error),
            _ => None,
        }
    }
}
