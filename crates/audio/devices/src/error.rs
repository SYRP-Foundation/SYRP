// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`DevicesError`].

use std::fmt;

use syrp_device_api::DeviceError;
use syrp_error::{Diagnostic, ErrorCode};

/// Errors from the device manager, catalogued in `errors/device.toml`.
///
/// ```
/// use syrp_devices::DevicesError;
/// use syrp_error::Diagnostic;
/// assert_eq!(DevicesError::NoDevice.code().as_str(), "SYRP-DEVICE-0601");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DevicesError {
    /// No registered device type has that name (`SYRP-DEVICE-0600`).
    #[non_exhaustive]
    UnknownDeviceType {
        /// The name that was asked for.
        name: String,
    },
    /// There is no device to open: no type is registered, the type lists no devices, or no
    /// device was open before a restart (`SYRP-DEVICE-0601`).
    NoDevice,
    /// A device type with that name is already registered (`SYRP-DEVICE-0602`).
    #[non_exhaustive]
    DuplicateDeviceType {
        /// The name both types have.
        name: String,
    },
    /// The saved state given to `initialise` is not one that `create_state_xml` wrote
    /// (`SYRP-DEVICE-0603`).
    #[non_exhaustive]
    InvalidState {
        /// What is wrong with it.
        reason: &'static str,
    },
    /// The backend refused; the code is the backend error's own.
    Device(DeviceError),
}

impl From<DeviceError> for DevicesError {
    fn from(error: DeviceError) -> Self {
        DevicesError::Device(error)
    }
}

impl fmt::Display for DevicesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownDeviceType { name } => {
                write!(f, "no audio device type is called {name:?}")
            }
            Self::NoDevice => f.write_str("there is no audio device to open"),
            Self::DuplicateDeviceType { name } => {
                write!(
                    f,
                    "an audio device type called {name:?} is already registered"
                )
            }
            Self::InvalidState { reason } => {
                write!(f, "the saved audio device settings are malformed: {reason}")
            }
            Self::Device(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for DevicesError {}

impl Diagnostic for DevicesError {
    fn code(&self) -> ErrorCode {
        match self {
            Self::UnknownDeviceType { .. } => ErrorCode::new("SYRP-DEVICE-0600"),
            Self::NoDevice => ErrorCode::new("SYRP-DEVICE-0601"),
            Self::DuplicateDeviceType { .. } => ErrorCode::new("SYRP-DEVICE-0602"),
            Self::InvalidState { .. } => ErrorCode::new("SYRP-DEVICE-0603"),
            Self::Device(error) => error.code(),
        }
    }
}
