//! What can go wrong between Syrp and a JACK server.

use std::fmt;

use syrp_device_api::DeviceError;
use syrp_error::{Diagnostic, ErrorCode};

/// Errors from the JACK backend, catalogued in `errors/device.toml`.
///
/// The [`AudioDevice`](syrp_device_api::AudioDevice) and
/// [`AudioDeviceType`](syrp_device_api::AudioDeviceType) methods can only return a
/// [`DeviceError`], so they convert with `From`; the inherent methods of this crate return the
/// full error.
/// ```
/// use syrp_audio_jack::JackError;
/// use syrp_device_api::DeviceError;
/// use syrp_error::Diagnostic;
/// assert_eq!(JackError::Unavailable.code().as_str(), "SYRP-DEVICE-0500");
/// assert_eq!(DeviceError::from(JackError::Unavailable), DeviceError::NotFound);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum JackError {
    /// libjack could not be loaded, or this platform is not supported (`SYRP-DEVICE-0500`).
    Unavailable,
    /// libjack is installed but no server is running (`SYRP-DEVICE-0501`).
    ServerNotRunning,
    /// The server refused the client (`SYRP-DEVICE-0502`).
    #[non_exhaustive]
    ClientRefused {
        /// The JACK status bits the server returned.
        status: u32,
    },
    /// A port could not be registered (`SYRP-DEVICE-0503`).
    #[non_exhaustive]
    PortRegistration {
        /// The short name of the port.
        port: String,
    },
    /// The client could not join the process graph (`SYRP-DEVICE-0504`).
    Activation,
    /// Two ports could not be connected or disconnected (`SYRP-DEVICE-0505`).
    #[non_exhaustive]
    Connection {
        /// The full name of the port the audio comes from.
        source: String,
        /// The full name of the port the audio goes to.
        destination: String,
    },
    /// This process already uses another JACK server (`SYRP-DEVICE-0506`).
    OtherServerInUse,
    /// A device contract error, with its own code (`SYRP-DEVICE-0001` to `0005`).
    Device(DeviceError),
}

impl fmt::Display for JackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JackError::Unavailable => f.write_str("JACK is not available on this machine"),
            JackError::ServerNotRunning => f.write_str("no JACK server is running"),
            JackError::ClientRefused { status } => {
                write!(f, "the JACK server refused the client (status {status:#x})")
            }
            JackError::PortRegistration { port } => {
                write!(f, "the JACK port \"{port}\" could not be registered")
            }
            JackError::Activation => f.write_str("the JACK client could not be activated"),
            JackError::Connection {
                source,
                destination,
            } => write!(
                f,
                "the JACK connection from \"{source}\" to \"{destination}\" could not be changed"
            ),
            JackError::OtherServerInUse => {
                f.write_str("this process is already connected to another JACK server")
            }
            JackError::Device(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for JackError {}

impl Diagnostic for JackError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            JackError::Unavailable => "SYRP-DEVICE-0500",
            JackError::ServerNotRunning => "SYRP-DEVICE-0501",
            JackError::ClientRefused { .. } => "SYRP-DEVICE-0502",
            JackError::PortRegistration { .. } => "SYRP-DEVICE-0503",
            JackError::Activation => "SYRP-DEVICE-0504",
            JackError::Connection { .. } => "SYRP-DEVICE-0505",
            JackError::OtherServerInUse => "SYRP-DEVICE-0506",
            JackError::Device(e) => return e.code(),
        })
    }
}

impl From<DeviceError> for JackError {
    fn from(e: DeviceError) -> Self {
        JackError::Device(e)
    }
}

impl From<JackError> for DeviceError {
    /// The nearest contract error: no libjack means the device cannot exist (`NotFound`);
    /// every other JACK failure means the server or its ports went away (`Disconnected`).
    fn from(e: JackError) -> Self {
        match e {
            JackError::Device(e) => e,
            JackError::Unavailable => DeviceError::NotFound,
            _ => DeviceError::Disconnected,
        }
    }
}
