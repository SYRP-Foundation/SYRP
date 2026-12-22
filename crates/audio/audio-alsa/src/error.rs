// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`AlsaError`], catalogued in `errors/device.toml` (codes 0400 to 0499).

use std::fmt;

use syrp_device_api::DeviceError;
use syrp_error::{Diagnostic, ErrorCode};

use crate::pcm::Errno;

/// Errors from the ALSA backend, with the negative errno alsa-lib returned.
///
/// The contract's trait methods return the nearest [`DeviceError`] instead (`From` does the
/// mapping); the `try_` methods and `last_error` keep the detail.
/// ```
/// use syrp_audio_alsa::AlsaError;
/// use syrp_device_api::DeviceError;
/// use syrp_error::Diagnostic;
/// let e = AlsaError::from(DeviceError::NotFound);
/// assert_eq!((e.code().as_str(), e.errno()), ("SYRP-DEVICE-0001", None));
/// assert_eq!(DeviceError::from(e), DeviceError::NotFound);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AlsaError {
    /// A PCM could not be opened (`SYRP-DEVICE-0400`).
    #[non_exhaustive]
    OpenFailed {
        /// The negative errno.
        errno: i32,
    },
    /// Another program has the PCM open (`SYRP-DEVICE-0401`).
    #[non_exhaustive]
    Busy {
        /// The negative errno.
        errno: i32,
    },
    /// The PCM accepts no configuration with the requested rate, buffer size and channels
    /// (`SYRP-DEVICE-0402`).
    #[non_exhaustive]
    Unsupported {
        /// The negative errno.
        errno: i32,
    },
    /// The stream failed and could not be recovered (`SYRP-DEVICE-0403`).
    #[non_exhaustive]
    StreamFailed {
        /// The negative errno.
        errno: i32,
    },
    /// The sound card has gone (`SYRP-DEVICE-0404`).
    #[non_exhaustive]
    Gone {
        /// The negative errno.
        errno: i32,
    },
    /// The cards or PCM names could not be listed (`SYRP-DEVICE-0405`).
    #[non_exhaustive]
    ListFailed {
        /// The negative errno.
        errno: i32,
    },
    /// The audio thread could not be started, or did not stop in time (`SYRP-DEVICE-0406`).
    ThreadFailed,
    /// An error the contract already names, with its own code.
    Device(DeviceError),
}

impl AlsaError {
    /// The negative errno from alsa-lib, if the error came from there.
    /// ```
    /// use syrp_audio_alsa::AlsaError;
    /// assert_eq!(AlsaError::ThreadFailed.errno(), None);
    /// ```
    #[must_use]
    pub const fn errno(self) -> Option<i32> {
        match self {
            AlsaError::OpenFailed { errno }
            | AlsaError::Busy { errno }
            | AlsaError::Unsupported { errno }
            | AlsaError::StreamFailed { errno }
            | AlsaError::Gone { errno }
            | AlsaError::ListFailed { errno } => Some(errno),
            AlsaError::ThreadFailed | AlsaError::Device(_) => None,
        }
    }

    /// The error for a failed open.
    pub(crate) fn opening(e: Errno) -> Self {
        match e {
            Errno::BUSY | Errno::AGAIN => AlsaError::Busy { errno: e.0 },
            _ if e.is_gone() => AlsaError::Gone { errno: e.0 },
            _ => AlsaError::OpenFailed { errno: e.0 },
        }
    }

    /// The error for a refused configuration.
    pub(crate) fn configuring(e: Errno) -> Self {
        if e.is_gone() {
            AlsaError::Gone { errno: e.0 }
        } else {
            AlsaError::Unsupported { errno: e.0 }
        }
    }

    /// The error for a stream that stopped by itself.
    pub(crate) fn streaming(e: Errno) -> Self {
        if e.is_gone() {
            AlsaError::Gone { errno: e.0 }
        } else {
            AlsaError::StreamFailed { errno: e.0 }
        }
    }
}

impl From<DeviceError> for AlsaError {
    fn from(e: DeviceError) -> Self {
        AlsaError::Device(e)
    }
}

impl From<AlsaError> for DeviceError {
    fn from(e: AlsaError) -> Self {
        match e {
            AlsaError::Device(e) => e,
            AlsaError::OpenFailed { errno } if errno == Errno::NOENT.0 => DeviceError::NotFound,
            AlsaError::Gone { .. } | AlsaError::StreamFailed { .. } => DeviceError::Disconnected,
            AlsaError::ThreadFailed => DeviceError::NotOpen,
            AlsaError::OpenFailed { .. }
            | AlsaError::Busy { .. }
            | AlsaError::Unsupported { .. }
            | AlsaError::ListFailed { .. } => DeviceError::UnsupportedSetup,
        }
    }
}

impl fmt::Display for AlsaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            AlsaError::OpenFailed { .. } => "the ALSA device could not be opened",
            AlsaError::Busy { .. } => "the ALSA device is in use by another program",
            AlsaError::Unsupported { .. } => "the ALSA device does not support that setup",
            AlsaError::StreamFailed { .. } => "the ALSA stream failed",
            AlsaError::Gone { .. } => "the sound card was disconnected",
            AlsaError::ListFailed { .. } => "the ALSA devices could not be listed",
            AlsaError::ThreadFailed => "the audio thread could not be started or stopped",
            AlsaError::Device(e) => return e.fmt(f),
        };
        match self.errno() {
            Some(errno) => write!(f, "{text} (errno {errno})"),
            None => f.write_str(text),
        }
    }
}

impl std::error::Error for AlsaError {}

impl Diagnostic for AlsaError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            AlsaError::OpenFailed { .. } => "SYRP-DEVICE-0400",
            AlsaError::Busy { .. } => "SYRP-DEVICE-0401",
            AlsaError::Unsupported { .. } => "SYRP-DEVICE-0402",
            AlsaError::StreamFailed { .. } => "SYRP-DEVICE-0403",
            AlsaError::Gone { .. } => "SYRP-DEVICE-0404",
            AlsaError::ListFailed { .. } => "SYRP-DEVICE-0405",
            AlsaError::ThreadFailed => "SYRP-DEVICE-0406",
            AlsaError::Device(e) => return e.code(),
        })
    }
}
