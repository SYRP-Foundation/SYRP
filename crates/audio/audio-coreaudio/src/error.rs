//! Backend errors, with the `OSStatus` the contract's `DeviceError` cannot carry.

use std::fmt;

use syrp_device_api::DeviceError;
use syrp_error::{Diagnostic, ErrorCode};

/// `kAudioHardwareBadObjectError`: the object id no longer names anything.
const BAD_OBJECT: i32 = i32::from_be_bytes(*b"!obj");
/// `kAudioHardwareBadDeviceError`: the object id no longer names a device.
const BAD_DEVICE: i32 = i32::from_be_bytes(*b"!dev");

/// Why a CoreAudio call failed. Codes are in `errors/device.toml`.
///
/// The inherent `try_...` methods return it; the `syrp-device-api` trait methods convert it to
/// the nearest [`DeviceError`], which loses the status.
/// ```
/// use syrp_audio_coreaudio::CoreAudioError;
/// use syrp_device_api::DeviceError;
/// use syrp_error::Diagnostic;
/// let e = CoreAudioError::Device(DeviceError::NotFound);
/// assert_eq!(e.code().as_str(), "SYRP-DEVICE-0001");
/// assert_eq!(DeviceError::from(e), DeviceError::NotFound);
/// assert_eq!(CoreAudioError::Unavailable.code().as_str(), "SYRP-DEVICE-0100");
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum CoreAudioError {
    /// A condition the device contract already names; it keeps the contract's code.
    Device(DeviceError),
    /// This operating system has no CoreAudio HAL (`SYRP-DEVICE-0100`).
    Unavailable,
    /// A HAL call failed (`SYRP-DEVICE-0101`).
    #[non_exhaustive]
    Status {
        /// What the backend was doing.
        operation: &'static str,
        /// The `OSStatus` the HAL returned.
        status: i32,
    },
    /// The device does not offer this sample rate (`SYRP-DEVICE-0102`).
    #[non_exhaustive]
    RateNotOffered {
        /// The rate asked for, in Hz.
        rate: f64,
    },
    /// The device does not offer this buffer size (`SYRP-DEVICE-0103`).
    #[non_exhaustive]
    BufferSizeNotOffered {
        /// The size asked for, in frames.
        frames: u32,
    },
    /// The setup names a channel the device does not have (`SYRP-DEVICE-0104`).
    #[non_exhaustive]
    ChannelsMissing {
        /// The channels the setup needs on one side.
        needed: u32,
        /// The channels the device has there.
        available: u32,
    },
    /// The device took a new setting but never confirmed it (`SYRP-DEVICE-0105`).
    #[non_exhaustive]
    NotConfirmed {
        /// The setting that did not change.
        setting: &'static str,
    },
    /// A stream carries something other than 32-bit float samples (`SYRP-DEVICE-0106`).
    NotFloat,
    /// There is no memory for the audio buffers (`SYRP-DEVICE-0107`).
    OutOfMemory,
}

impl CoreAudioError {
    /// The `OSStatus` behind this error, if a HAL call returned one.
    /// ```
    /// assert_eq!(syrp_audio_coreaudio::CoreAudioError::Unavailable.os_status(), None);
    /// ```
    #[must_use]
    pub const fn os_status(&self) -> Option<i32> {
        match self {
            CoreAudioError::Status { status, .. } => Some(*status),
            _ => None,
        }
    }
}

/// Shows a status as the HAL's headers write it: a four-character code when it is one.
struct ShowStatus(i32);

impl fmt::Display for ShowStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let bytes = self.0.to_be_bytes();
        match std::str::from_utf8(&bytes) {
            Ok(s) if s.bytes().all(|b| (b' '..=b'~').contains(&b)) => write!(f, "'{s}'"),
            _ => write!(f, "{}", self.0),
        }
    }
}

impl fmt::Display for CoreAudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CoreAudioError::Device(e) => e.fmt(f),
            CoreAudioError::Unavailable => f.write_str("CoreAudio exists only on macOS"),
            CoreAudioError::Status { operation, status } => {
                write!(
                    f,
                    "CoreAudio could not {operation}: status {}",
                    ShowStatus(*status)
                )
            }
            CoreAudioError::RateNotOffered { rate } => {
                write!(f, "the device does not offer a sample rate of {rate} Hz")
            }
            CoreAudioError::BufferSizeNotOffered { frames } => {
                write!(f, "the device does not offer buffers of {frames} frames")
            }
            CoreAudioError::ChannelsMissing { needed, available } => write!(
                f,
                "the setup needs {needed} channels on one side and the device has {available}"
            ),
            CoreAudioError::NotConfirmed { setting } => {
                write!(f, "the device did not confirm its new {setting} in time")
            }
            CoreAudioError::NotFloat => {
                f.write_str("the device has a stream that does not carry 32-bit float samples")
            }
            CoreAudioError::OutOfMemory => f.write_str("no memory for the audio buffers"),
        }
    }
}

impl std::error::Error for CoreAudioError {}

impl Diagnostic for CoreAudioError {
    fn code(&self) -> ErrorCode {
        match self {
            CoreAudioError::Device(e) => e.code(),
            CoreAudioError::Unavailable => ErrorCode::new("SYRP-DEVICE-0100"),
            CoreAudioError::Status { .. } => ErrorCode::new("SYRP-DEVICE-0101"),
            CoreAudioError::RateNotOffered { .. } => ErrorCode::new("SYRP-DEVICE-0102"),
            CoreAudioError::BufferSizeNotOffered { .. } => ErrorCode::new("SYRP-DEVICE-0103"),
            CoreAudioError::ChannelsMissing { .. } => ErrorCode::new("SYRP-DEVICE-0104"),
            CoreAudioError::NotConfirmed { .. } => ErrorCode::new("SYRP-DEVICE-0105"),
            CoreAudioError::NotFloat => ErrorCode::new("SYRP-DEVICE-0106"),
            CoreAudioError::OutOfMemory => ErrorCode::new("SYRP-DEVICE-0107"),
        }
    }
}

impl From<DeviceError> for CoreAudioError {
    fn from(e: DeviceError) -> Self {
        CoreAudioError::Device(e)
    }
}

/// The nearest contract error: a status that says the object has gone is `Disconnected`, every
/// other failure to run a setup is `UnsupportedSetup`.
impl From<CoreAudioError> for DeviceError {
    fn from(e: CoreAudioError) -> Self {
        match e {
            CoreAudioError::Device(e) => e,
            CoreAudioError::Unavailable => DeviceError::NotFound,
            CoreAudioError::Status {
                status: BAD_OBJECT | BAD_DEVICE,
                ..
            } => DeviceError::Disconnected,
            CoreAudioError::Status { .. }
            | CoreAudioError::RateNotOffered { .. }
            | CoreAudioError::BufferSizeNotOffered { .. }
            | CoreAudioError::ChannelsMissing { .. }
            | CoreAudioError::NotConfirmed { .. }
            | CoreAudioError::NotFloat
            | CoreAudioError::OutOfMemory => DeviceError::UnsupportedSetup,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(status: i32) -> CoreAudioError {
        CoreAudioError::Status {
            operation: "read the device list",
            status,
        }
    }

    #[test]
    fn b1_errors_carry_the_os_status_and_show_four_character_codes() {
        let e = status(BAD_DEVICE);
        assert_eq!(e.os_status(), Some(0x2164_6576));
        assert_eq!(
            e.to_string(),
            "CoreAudio could not read the device list: status '!dev'"
        );
        assert!(status(-50).to_string().ends_with("status -50"));
        assert_eq!(e.code().as_str(), "SYRP-DEVICE-0101");
    }

    #[test]
    fn b1_errors_map_to_the_nearest_device_error() {
        assert_eq!(
            DeviceError::from(status(BAD_OBJECT)),
            DeviceError::Disconnected
        );
        assert_eq!(
            DeviceError::from(status(BAD_DEVICE)),
            DeviceError::Disconnected
        );
        assert_eq!(
            DeviceError::from(status(-50)),
            DeviceError::UnsupportedSetup
        );
        assert_eq!(
            DeviceError::from(CoreAudioError::Unavailable),
            DeviceError::NotFound
        );
        let e = CoreAudioError::from(DeviceError::NotOpen);
        assert_eq!(
            (e.code(), DeviceError::from(e)),
            (DeviceError::NotOpen.code(), DeviceError::NotOpen)
        );
    }

    #[test]
    fn b1_error_codes_are_catalogued() {
        let catalogue = include_str!("../../../../errors/device.toml");
        for e in [
            CoreAudioError::Unavailable,
            status(0),
            CoreAudioError::RateNotOffered { rate: 1.0 },
            CoreAudioError::BufferSizeNotOffered { frames: 1 },
            CoreAudioError::ChannelsMissing {
                needed: 2,
                available: 1,
            },
            CoreAudioError::NotConfirmed { setting: "rate" },
            CoreAudioError::NotFloat,
            CoreAudioError::OutOfMemory,
        ] {
            let line = format!("code = \"{}\"", e.code());
            assert!(catalogue.lines().any(|l| l == line), "{line}");
        }
    }
}
