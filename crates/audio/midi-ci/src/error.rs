// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`MidiCiError`], catalogued in `errors/midici.toml`.

use std::fmt;

use syrp_error::{Diagnostic, ErrorCode};

/// Errors from this crate.
/// ```
/// use syrp_error::Diagnostic;
/// let e = syrp_midi_ci::Muid::new(1 << 28).unwrap_err();
/// assert_eq!(e.code().as_str(), "SYRP-MIDICI-0004");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MidiCiError {
    /// The bytes are not a MIDI-CI message at all (`SYRP-MIDICI-0001`).
    NotMidiCi,
    /// A MIDI-CI message that is cut short or has an invalid field (`SYRP-MIDICI-0002`).
    Malformed,
    /// A message format version that this crate cannot read (`SYRP-MIDICI-0003`).
    UnsupportedVersion,
    /// A value that does not fit its message field (`SYRP-MIDICI-0004`).
    ValueOutOfRange,
    /// A property encoding this build cannot handle (`SYRP-MIDICI-0005`).
    UnsupportedEncoding,
    /// Bytes that are not valid in the encoding they claim (`SYRP-MIDICI-0006`).
    InvalidEncoding,
    /// Decoded data larger than the caller's limit (`SYRP-MIDICI-0007`).
    TooLarge,
    /// A message larger than the receiver accepts, or than the options allow to send
    /// (`SYRP-MIDICI-0008`).
    MessageTooLarge,
    /// No device with this MUID was discovered (`SYRP-MIDICI-0009`).
    UnknownDevice,
    /// The device options do not list this feature (`SYRP-MIDICI-0010`).
    FeatureDisabled,
    /// This device has no such profile at that address (`SYRP-MIDICI-0011`).
    UnknownProfile,
    /// A property exchange header is not the JSON it should be (`SYRP-MIDICI-0012`).
    InvalidHeader,
    /// The device already works on as many requests as it can (`SYRP-MIDICI-0013`).
    TooManyRequests,
}

impl fmt::Display for MidiCiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            MidiCiError::NotMidiCi => "not a MIDI-CI message",
            MidiCiError::Malformed => "malformed MIDI-CI message",
            MidiCiError::UnsupportedVersion => "unsupported MIDI-CI message version",
            MidiCiError::ValueOutOfRange => "value does not fit its MIDI-CI field",
            MidiCiError::UnsupportedEncoding => "unsupported property encoding",
            MidiCiError::InvalidEncoding => "invalid data for the property encoding",
            MidiCiError::TooLarge => "decoded property data exceeds the size limit",
            MidiCiError::MessageTooLarge => "MIDI-CI message too large for the receiver",
            MidiCiError::FeatureDisabled => "the MIDI-CI device options leave this feature out",
            MidiCiError::TooManyRequests => "too many property requests to this device at once",
            MidiCiError::InvalidHeader => "invalid property exchange header",
            MidiCiError::UnknownProfile => "the device has no such profile at this address",
            MidiCiError::UnknownDevice => "no MIDI-CI device with this MUID is known",
        })
    }
}

impl std::error::Error for MidiCiError {}

impl Diagnostic for MidiCiError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            MidiCiError::NotMidiCi => "SYRP-MIDICI-0001",
            MidiCiError::Malformed => "SYRP-MIDICI-0002",
            MidiCiError::UnsupportedVersion => "SYRP-MIDICI-0003",
            MidiCiError::ValueOutOfRange => "SYRP-MIDICI-0004",
            MidiCiError::UnsupportedEncoding => "SYRP-MIDICI-0005",
            MidiCiError::InvalidEncoding => "SYRP-MIDICI-0006",
            MidiCiError::TooLarge => "SYRP-MIDICI-0007",
            MidiCiError::MessageTooLarge => "SYRP-MIDICI-0008",
            MidiCiError::FeatureDisabled => "SYRP-MIDICI-0010",
            MidiCiError::TooManyRequests => "SYRP-MIDICI-0013",
            MidiCiError::InvalidHeader => "SYRP-MIDICI-0012",
            MidiCiError::UnknownProfile => "SYRP-MIDICI-0011",
            MidiCiError::UnknownDevice => "SYRP-MIDICI-0009",
        })
    }
}
