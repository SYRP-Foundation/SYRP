//! What can go wrong between Syrp and a PipeWire daemon.

use std::fmt;

use syrp_device_api::DeviceError;
use syrp_error::{Diagnostic, ErrorCode};

/// Errors from the PipeWire backend, catalogued in `errors/device.toml`.
///
/// The [`AudioDevice`](syrp_device_api::AudioDevice) and
/// [`AudioDeviceType`](syrp_device_api::AudioDeviceType) methods can only return a
/// [`DeviceError`], so they convert with `From`; the inherent methods of this crate return the
/// full error.
/// ```
/// use syrp_audio_pipewire::PipeWireError;
/// use syrp_device_api::DeviceError;
/// use syrp_error::Diagnostic;
/// assert_eq!(PipeWireError::Unavailable.code().as_str(), "SYRP-DEVICE-0550");
/// assert_eq!(DeviceError::from(PipeWireError::Unavailable), DeviceError::NotFound);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PipeWireError {
    /// libpipewire could not be loaded or set up, or this platform is not supported
    /// (`SYRP-DEVICE-0550`).
    Unavailable,
    /// libpipewire is installed but no daemon answers (`SYRP-DEVICE-0551`).
    DaemonNotRunning,
    /// The daemon did not finish a step in time (`SYRP-DEVICE-0552`).
    #[non_exhaustive]
    Timeout {
        /// What was being waited for.
        step: &'static str,
    },
    /// The daemon refused the application's node or one of its ports (`SYRP-DEVICE-0553`).
    NodeRefused,
    /// The application's node could not be linked to the device (`SYRP-DEVICE-0554`).
    LinkFailed,
    /// A device contract error, with its own code (`SYRP-DEVICE-0001` to `0005`).
    Device(DeviceError),
}

impl fmt::Display for PipeWireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PipeWireError::Unavailable => f.write_str("PipeWire is not available on this machine"),
            PipeWireError::DaemonNotRunning => f.write_str("no PipeWire daemon is running"),
            PipeWireError::Timeout { step } => {
                write!(f, "the PipeWire daemon did not answer in time ({step})")
            }
            PipeWireError::NodeRefused => f.write_str("the PipeWire daemon refused the audio node"),
            PipeWireError::LinkFailed => {
                f.write_str("the audio node could not be linked to the PipeWire device")
            }
            PipeWireError::Device(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for PipeWireError {}

impl Diagnostic for PipeWireError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            PipeWireError::Unavailable => "SYRP-DEVICE-0550",
            PipeWireError::DaemonNotRunning => "SYRP-DEVICE-0551",
            PipeWireError::Timeout { .. } => "SYRP-DEVICE-0552",
            PipeWireError::NodeRefused => "SYRP-DEVICE-0553",
            PipeWireError::LinkFailed => "SYRP-DEVICE-0554",
            PipeWireError::Device(e) => return e.code(),
        })
    }
}

impl From<DeviceError> for PipeWireError {
    fn from(e: DeviceError) -> Self {
        PipeWireError::Device(e)
    }
}

impl From<PipeWireError> for DeviceError {
    /// The nearest contract error: no libpipewire means the device cannot exist (`NotFound`);
    /// every other PipeWire failure means the daemon or the device went away (`Disconnected`).
    fn from(e: PipeWireError) -> Self {
        match e {
            PipeWireError::Device(e) => e,
            PipeWireError::Unavailable => DeviceError::NotFound,
            _ => DeviceError::Disconnected,
        }
    }
}
