// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Errors from the Windows MIDI backends.

use std::fmt;

use syrp_device_api::DeviceError;
use syrp_error::{Diagnostic, ErrorCode};

// MMRESULT values (public WinMM documentation) that map to something better than the default.
const MMSYSERR_BADDEVICEID: u32 = 2;
const MMSYSERR_ALLOCATED: u32 = 4;
const MMSYSERR_NOMEM: u32 = 7;
const MMSYSERR_INVALFLAG: u32 = 10;
const MMSYSERR_INVALPARAM: u32 = 11;
const MIDIERR_NOTREADY: u32 = 67;

/// What went wrong in a Windows MIDI backend, catalogued in `errors/device.toml`.
///
/// The `syrp-device-api` traits can only return a [`DeviceError`], so each value maps to the
/// nearest one through `From`; `WinMmDeviceType::last_error` has the original.
/// ```
/// use syrp_device_api::DeviceError;
/// use syrp_midi_windows::WindowsMidiError;
/// assert_eq!(DeviceError::from(WindowsMidiError::PortNotFound), DeviceError::NotFound);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum WindowsMidiError {
    /// A WinMM function returned an error (`SYRP-DEVICE-0800`).
    #[non_exhaustive]
    WinMm {
        /// The WinMM function.
        call: &'static str,
        /// The `MMRESULT` it returned.
        mmresult: u32,
    },
    /// Another Windows function failed (`SYRP-DEVICE-0801`).
    #[non_exhaustive]
    System {
        /// The function.
        call: &'static str,
        /// The failure as an `HRESULT`.
        hresult: i32,
    },
    /// No port has that id now (`SYRP-DEVICE-0802`).
    PortNotFound,
    /// The open port's device was removed (`SYRP-DEVICE-0803`).
    PortRemoved,
    /// The message has no MIDI 1.0 wire form, as with SMF meta events (`SYRP-DEVICE-0804`).
    NotSendable,
    /// The driver did not finish a SysEx in time (`SYRP-DEVICE-0805`).
    SysExTimeout,
    /// There was no memory for a message's buffer (`SYRP-DEVICE-0806`).
    OutOfMemory,
    /// Windows MIDI Services is not installed, not supported by this version of Windows, or
    /// switched off (`SYRP-DEVICE-0807`). WinMM still works.
    ServicesUnavailable,
    /// This MIDI API cannot create virtual ports or endpoints (`SYRP-DEVICE-0808`). WinMM never
    /// can.
    VirtualUnsupported,
    /// The name or details of a virtual endpoint break a limit (`SYRP-DEVICE-0809`).
    InvalidUmpDetails,
    /// Windows MIDI Services refused to create a virtual endpoint, for example because its
    /// product instance id is in use (`SYRP-DEVICE-0810`).
    VirtualRefused,
}

impl fmt::Display for WindowsMidiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WinMm { call, mmresult } => write!(f, "{call} failed with MMRESULT {mmresult}"),
            Self::System { call, hresult } => {
                write!(f, "{call} failed with HRESULT {hresult:#010x}")
            }
            Self::PortNotFound => f.write_str("no MIDI port has that id"),
            Self::PortRemoved => f.write_str("the MIDI port's device was removed"),
            Self::NotSendable => f.write_str("the message cannot be sent over MIDI 1.0"),
            Self::SysExTimeout => f.write_str("the MIDI driver did not finish a SysEx in time"),
            Self::OutOfMemory => f.write_str("no memory for a MIDI message buffer"),
            Self::ServicesUnavailable => f.write_str("Windows MIDI Services is not available"),
            Self::VirtualUnsupported => f.write_str("virtual MIDI ports are not supported here"),
            Self::InvalidUmpDetails => {
                f.write_str("the name or details of the virtual endpoint are not valid")
            }
            Self::VirtualRefused => f.write_str("Windows refused to create the virtual endpoint"),
        }
    }
}

impl std::error::Error for WindowsMidiError {}

impl Diagnostic for WindowsMidiError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::WinMm { .. } => "SYRP-DEVICE-0800",
            Self::System { .. } => "SYRP-DEVICE-0801",
            Self::PortNotFound => "SYRP-DEVICE-0802",
            Self::PortRemoved => "SYRP-DEVICE-0803",
            Self::NotSendable => "SYRP-DEVICE-0804",
            Self::SysExTimeout => "SYRP-DEVICE-0805",
            Self::OutOfMemory => "SYRP-DEVICE-0806",
            Self::ServicesUnavailable => "SYRP-DEVICE-0807",
            Self::VirtualUnsupported => "SYRP-DEVICE-0808",
            Self::InvalidUmpDetails => "SYRP-DEVICE-0809",
            Self::VirtualRefused => "SYRP-DEVICE-0810",
        })
    }
}

impl From<WindowsMidiError> for DeviceError {
    /// The nearest contract error. A port that is busy or held by another program is
    /// `AlreadyRunning`; a WinMM failure with no closer match is `Disconnected`.
    fn from(e: WindowsMidiError) -> Self {
        match e {
            WindowsMidiError::PortNotFound | WindowsMidiError::ServicesUnavailable => {
                Self::NotFound
            }
            WindowsMidiError::WinMm { mmresult, .. } => match mmresult {
                MMSYSERR_BADDEVICEID => Self::NotFound,
                MMSYSERR_ALLOCATED | MIDIERR_NOTREADY => Self::AlreadyRunning,
                MMSYSERR_NOMEM | MMSYSERR_INVALFLAG | MMSYSERR_INVALPARAM => Self::UnsupportedSetup,
                _ => Self::Disconnected,
            },
            WindowsMidiError::NotSendable
            | WindowsMidiError::OutOfMemory
            | WindowsMidiError::VirtualUnsupported
            | WindowsMidiError::InvalidUmpDetails
            | WindowsMidiError::VirtualRefused => Self::UnsupportedSetup,
            WindowsMidiError::System { .. }
            | WindowsMidiError::PortRemoved
            | WindowsMidiError::SysExTimeout => Self::Disconnected,
        }
    }
}
