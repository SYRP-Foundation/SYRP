// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The backend's own error type and its mapping onto the device contract's.

use std::fmt;

use syrp_device_api::DeviceError;
use syrp_error::{Diagnostic, ErrorCode};

/// CoreMIDI's status for an endpoint reference it no longer knows.
const UNKNOWN_ENDPOINT: i32 = -10834;
/// CoreMIDI's status for an object that does not exist.
const OBJECT_NOT_FOUND: i32 = -10842;

/// Errors from the CoreMIDI backend, catalogued in `errors/device.toml`.
///
/// Failures reported by CoreMIDI carry its `OSStatus`. The contract's trait methods return the
/// nearest [`DeviceError`] instead; `CoreMidiDeviceType::take_error` has the original.
/// ```
/// use syrp_error::Diagnostic;
/// use syrp_midi_coremidi::CoreMidiError;
/// let e = CoreMidiError::PortCreate { status: -10844 };
/// assert_eq!((e.code().as_str(), e.os_status()), ("SYRP-DEVICE-0701", Some(-10844)));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CoreMidiError {
    /// CoreMIDI refused to create the process's client (`SYRP-DEVICE-0700`).
    ClientCreate {
        /// The `OSStatus` CoreMIDI returned.
        status: i32,
    },
    /// CoreMIDI refused to create an input or output port (`SYRP-DEVICE-0701`).
    PortCreate {
        /// The `OSStatus` CoreMIDI returned.
        status: i32,
    },
    /// An input port could not be connected to its source (`SYRP-DEVICE-0702`).
    Connect {
        /// The `OSStatus` CoreMIDI returned.
        status: i32,
    },
    /// CoreMIDI did not accept an outgoing event list (`SYRP-DEVICE-0703`).
    Send {
        /// The `OSStatus` CoreMIDI returned.
        status: i32,
    },
    /// Received words are not a well-formed Universal MIDI Packet (`SYRP-DEVICE-0704`).
    MalformedUmp,
    /// A SysEx packet arrived out of sequence (`SYRP-DEVICE-0705`).
    SysExSequence,
    /// An incoming SysEx is longer than [`MAX_SYSEX_BYTES`](crate::MAX_SYSEX_BYTES)
    /// (`SYRP-DEVICE-0706`).
    SysExTooLong,
    /// The message has no form that can go to a MIDI device (`SYRP-DEVICE-0707`).
    NotSendable,
    /// CoreMIDI refused to create a virtual endpoint (`SYRP-DEVICE-0708`).
    EndpointCreate {
        /// The `OSStatus` CoreMIDI returned.
        status: i32,
    },
    /// This version of the system has no virtual UMP endpoints (`SYRP-DEVICE-0709`).
    UmpUnsupported,
    /// A virtual UMP endpoint's name or details break a documented limit (`SYRP-DEVICE-0710`).
    InvalidUmpDetails,
    /// One of the device contract's own errors, with its code: the endpoint was not found or
    /// has disconnected.
    Device(DeviceError),
}

impl CoreMidiError {
    const fn parts(self) -> (&'static str, &'static str) {
        match self {
            CoreMidiError::ClientCreate { .. } => {
                ("SYRP-DEVICE-0700", "CoreMIDI could not create a client")
            }
            CoreMidiError::PortCreate { .. } => {
                ("SYRP-DEVICE-0701", "CoreMIDI could not create a port")
            }
            CoreMidiError::Connect { .. } => (
                "SYRP-DEVICE-0702",
                "CoreMIDI could not connect to the source",
            ),
            CoreMidiError::Send { .. } => {
                ("SYRP-DEVICE-0703", "CoreMIDI did not accept the message")
            }
            CoreMidiError::MalformedUmp => (
                "SYRP-DEVICE-0704",
                "received words are not a Universal MIDI Packet",
            ),
            CoreMidiError::SysExSequence => {
                ("SYRP-DEVICE-0705", "a SysEx packet arrived out of sequence")
            }
            CoreMidiError::SysExTooLong => ("SYRP-DEVICE-0706", "an incoming SysEx is too long"),
            CoreMidiError::NotSendable => (
                "SYRP-DEVICE-0707",
                "the message cannot be sent to a MIDI device",
            ),
            CoreMidiError::EndpointCreate { .. } => (
                "SYRP-DEVICE-0708",
                "CoreMIDI could not create a virtual endpoint",
            ),
            CoreMidiError::UmpUnsupported => (
                "SYRP-DEVICE-0709",
                "this system has no virtual UMP endpoints",
            ),
            CoreMidiError::InvalidUmpDetails => (
                "SYRP-DEVICE-0710",
                "the UMP endpoint's name or details are out of range",
            ),
            // Callers use the inner error's own code and text.
            CoreMidiError::Device(_) => ("SYRP-DEVICE-0001", "device error"),
        }
    }

    /// The `OSStatus` behind the error, if CoreMIDI reported it.
    /// ```
    /// assert_eq!(syrp_midi_coremidi::CoreMidiError::NotSendable.os_status(), None);
    /// ```
    #[must_use]
    pub const fn os_status(self) -> Option<i32> {
        match self {
            CoreMidiError::ClientCreate { status }
            | CoreMidiError::PortCreate { status }
            | CoreMidiError::Connect { status }
            | CoreMidiError::Send { status }
            | CoreMidiError::EndpointCreate { status } => Some(status),
            _ => None,
        }
    }
}

impl fmt::Display for CoreMidiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let CoreMidiError::Device(error) = self {
            return error.fmt(f);
        }
        f.write_str(self.parts().1)?;
        match self.os_status() {
            Some(status) => write!(f, " (OSStatus {status})"),
            None => Ok(()),
        }
    }
}

impl std::error::Error for CoreMidiError {}

impl Diagnostic for CoreMidiError {
    fn code(&self) -> ErrorCode {
        match self {
            CoreMidiError::Device(error) => error.code(),
            _ => ErrorCode::new(self.parts().0),
        }
    }
}

/// The nearest contract error. The contract has no "the OS refused" variant, so a client, port
/// or connection that could not be made is [`DeviceError::NotOpen`].
/// ```
/// use syrp_device_api::DeviceError;
/// use syrp_midi_coremidi::CoreMidiError;
/// assert_eq!(DeviceError::from(CoreMidiError::NotSendable), DeviceError::UnsupportedSetup);
/// ```
impl From<CoreMidiError> for DeviceError {
    fn from(error: CoreMidiError) -> Self {
        match error {
            CoreMidiError::Device(error) => error,
            CoreMidiError::Connect {
                status: UNKNOWN_ENDPOINT | OBJECT_NOT_FOUND,
            }
            | CoreMidiError::Send { .. } => DeviceError::Disconnected,
            CoreMidiError::ClientCreate { .. }
            | CoreMidiError::PortCreate { .. }
            | CoreMidiError::EndpointCreate { .. }
            | CoreMidiError::Connect { .. } => DeviceError::NotOpen,
            _ => DeviceError::UnsupportedSetup,
        }
    }
}

/// ```
/// use syrp_device_api::DeviceError;
/// use syrp_midi_coremidi::CoreMidiError;
/// let error: CoreMidiError = DeviceError::Disconnected.into();
/// assert_eq!(error, CoreMidiError::Device(DeviceError::Disconnected));
/// ```
impl From<DeviceError> for CoreMidiError {
    fn from(error: DeviceError) -> Self {
        CoreMidiError::Device(error)
    }
}
