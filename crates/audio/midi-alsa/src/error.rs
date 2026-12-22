// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The backend's own error type and its mapping onto the device contract's.

use std::fmt;

use syrp_device_api::DeviceError;
use syrp_error::{Diagnostic, ErrorCode};

// Linux error numbers, spelled out so that this module also builds on other systems.
const ENOENT: i32 = 2;
const ENXIO: i32 = 6;
const ENODEV: i32 = 19;

/// Errors from the ALSA MIDI backend, catalogued in `errors/device.toml`.
///
/// Failures reported by alsa-lib carry its negative error number. The contract's trait methods
/// return the nearest [`DeviceError`] instead.
/// ```
/// use syrp_error::Diagnostic;
/// use syrp_midi_alsa::AlsaMidiError;
/// let e = AlsaMidiError::Open { errno: -2 };
/// assert_eq!((e.code().as_str(), e.errno()), ("SYRP-DEVICE-0900", Some(-2)));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AlsaMidiError {
    /// The ALSA sequencer could not be opened (`SYRP-DEVICE-0900`).
    Open {
        /// The negative error number alsa-lib returned.
        errno: i32,
    },
    /// A sequencer port could not be created (`SYRP-DEVICE-0901`).
    PortCreate {
        /// The negative error number alsa-lib returned.
        errno: i32,
    },
    /// A port could not be connected to the device's port (`SYRP-DEVICE-0902`).
    Connect {
        /// The negative error number alsa-lib returned.
        errno: i32,
    },
    /// The sequencer did not accept an outgoing event (`SYRP-DEVICE-0903`).
    Send {
        /// The negative error number alsa-lib returned.
        errno: i32,
    },
    /// A received sequencer event has fields outside MIDI's ranges (`SYRP-DEVICE-0904`).
    MalformedEvent,
    /// A SysEx event arrived out of sequence (`SYRP-DEVICE-0905`).
    SysExSequence,
    /// An incoming SysEx is longer than 16 MiB (`SYRP-DEVICE-0906`).
    SysExTooLong,
    /// The message has no form that can go to a MIDI device (`SYRP-DEVICE-0907`).
    NotSendable,
    /// The thread that receives MIDI could not be started (`SYRP-DEVICE-0908`).
    ThreadStart,
    /// This kernel or alsa-lib has no MIDI 2.0 support (`SYRP-DEVICE-0909`).
    UmpUnsupported,
    /// A UMP endpoint could not be opened (`SYRP-DEVICE-0910`).
    UmpOpen {
        /// The negative error number alsa-lib returned.
        errno: i32,
    },
    /// The name or details of a virtual UMP endpoint break a limit (`SYRP-DEVICE-0911`).
    InvalidUmpDetails,
    /// Received words are not a well-formed Universal MIDI Packet (`SYRP-DEVICE-0912`).
    MalformedUmp,
    /// The device contract's error for the same situation, with its code.
    Device(DeviceError),
}

impl AlsaMidiError {
    const fn parts(self) -> (&'static str, &'static str) {
        match self {
            Self::Open { .. } => ("SYRP-DEVICE-0900", "the ALSA sequencer could not be opened"),
            Self::PortCreate { .. } => ("SYRP-DEVICE-0901", "ALSA could not create a port"),
            Self::Connect { .. } => ("SYRP-DEVICE-0902", "ALSA could not connect the ports"),
            Self::Send { .. } => ("SYRP-DEVICE-0903", "ALSA did not accept the message"),
            Self::MalformedEvent => (
                "SYRP-DEVICE-0904",
                "a received sequencer event is not valid MIDI",
            ),
            Self::SysExSequence => ("SYRP-DEVICE-0905", "a SysEx event arrived out of sequence"),
            Self::SysExTooLong => ("SYRP-DEVICE-0906", "an incoming SysEx is too long"),
            Self::NotSendable => (
                "SYRP-DEVICE-0907",
                "the message cannot be sent to a MIDI device",
            ),
            Self::ThreadStart => (
                "SYRP-DEVICE-0908",
                "the MIDI receive thread could not be started",
            ),
            Self::UmpUnsupported => (
                "SYRP-DEVICE-0909",
                "this kernel or alsa-lib does not support MIDI 2.0",
            ),
            Self::UmpOpen { .. } => ("SYRP-DEVICE-0910", "the UMP endpoint could not be opened"),
            Self::InvalidUmpDetails => (
                "SYRP-DEVICE-0911",
                "the UMP endpoint's name or details break a limit",
            ),
            Self::MalformedUmp => (
                "SYRP-DEVICE-0912",
                "received words are not a Universal MIDI Packet",
            ),
            // `code` and `Display` ask the contract's error instead.
            Self::Device(_) => ("", ""),
        }
    }

    /// The negative error number behind the error, if alsa-lib reported one.
    /// ```
    /// assert_eq!(syrp_midi_alsa::AlsaMidiError::NotSendable.errno(), None);
    /// ```
    #[must_use]
    pub const fn errno(self) -> Option<i32> {
        match self {
            Self::Open { errno }
            | Self::PortCreate { errno }
            | Self::Connect { errno }
            | Self::Send { errno }
            | Self::UmpOpen { errno } => Some(errno),
            _ => None,
        }
    }
}

impl fmt::Display for AlsaMidiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Self::Device(error) = self {
            return error.fmt(f);
        }
        f.write_str(self.parts().1)?;
        match self.errno() {
            Some(errno) => write!(f, " (errno {errno})"),
            None => Ok(()),
        }
    }
}

impl std::error::Error for AlsaMidiError {}

impl Diagnostic for AlsaMidiError {
    fn code(&self) -> ErrorCode {
        match self {
            Self::Device(error) => error.code(),
            _ => ErrorCode::new(self.parts().0),
        }
    }
}

/// The nearest contract error. The contract has no "the OS refused" variant, so everything that
/// is neither a missing device nor an unsendable message is [`DeviceError::NotOpen`].
/// ```
/// use syrp_device_api::DeviceError;
/// use syrp_midi_alsa::AlsaMidiError;
/// assert_eq!(DeviceError::from(AlsaMidiError::NotSendable), DeviceError::UnsupportedSetup);
/// ```
impl From<AlsaMidiError> for DeviceError {
    fn from(error: AlsaMidiError) -> Self {
        match error {
            AlsaMidiError::Device(error) => error,
            AlsaMidiError::Connect { errno }
            | AlsaMidiError::Send { errno }
            | AlsaMidiError::UmpOpen { errno }
                if [ENOENT, ENXIO, ENODEV].contains(&errno.wrapping_neg()) =>
            {
                DeviceError::Disconnected
            }
            AlsaMidiError::Open { .. }
            | AlsaMidiError::PortCreate { .. }
            | AlsaMidiError::Connect { .. }
            | AlsaMidiError::Send { .. }
            | AlsaMidiError::UmpOpen { .. }
            | AlsaMidiError::ThreadStart => DeviceError::NotOpen,
            _ => DeviceError::UnsupportedSetup,
        }
    }
}
