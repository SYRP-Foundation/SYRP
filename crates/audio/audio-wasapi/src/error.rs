// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`WasapiError`]: a failed Windows call with its `HRESULT`, or a contract error.

use std::borrow::Cow;
use std::fmt;

use syrp_device_api::DeviceError;
use syrp_error::{Diagnostic, ErrorCode};

/// What went wrong in a [`WasapiError`].
/// ```
/// use syrp_audio_wasapi::{WasapiError, WasapiErrorKind};
/// let in_use = WasapiError::from_hresult("IAudioClient::Initialize", 0x8889_000A_u32 as i32);
/// assert_eq!(in_use.kind(), WasapiErrorKind::DeviceInUse);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum WasapiErrorKind {
    /// A Windows call failed for a reason with no kind of its own (`SYRP-DEVICE-0200`).
    CallFailed,
    /// Another stream holds the endpoint (`SYRP-DEVICE-0201`).
    DeviceInUse,
    /// The user has turned exclusive mode off for the endpoint (`SYRP-DEVICE-0202`).
    ExclusiveModeNotAllowed,
    /// The endpoint or the audio engine refused the format (`SYRP-DEVICE-0203`).
    UnsupportedFormat,
    /// The endpoint was unplugged, disabled or reconfigured (`SYRP-DEVICE-0204`).
    Invalidated,
    /// The Windows audio service is not running (`SYRP-DEVICE-0205`).
    ServiceNotRunning,
    /// A thread of this crate could not be started (`SYRP-DEVICE-0206`).
    ThreadFailed,
    /// The request broke the device contract; no Windows call failed. Carries the contract's
    /// own code.
    Contract(DeviceError),
}

/// An error from the WASAPI backend: its [`kind`](Self::kind), the operation that failed and
/// the `HRESULT` Windows returned, if a Windows call failed.
///
/// Inherent methods return it. The `syrp-device-api` trait methods return the nearest
/// [`DeviceError`] instead, through [`to_device_error`](Self::to_device_error).
/// ```
/// use syrp_audio_wasapi::WasapiError;
/// use syrp_error::Diagnostic;
/// let e = WasapiError::from_hresult("IAudioClient::Start", 0x8889_0004_u32 as i32);
/// assert_eq!(e.code().as_str(), "SYRP-DEVICE-0204");
/// assert_eq!(e.hresult(), Some(0x8889_0004_u32 as i32));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WasapiError {
    kind: WasapiErrorKind,
    operation: &'static str,
    hresult: Option<i32>,
}

impl WasapiError {
    /// Classifies the failure `hresult` of the Windows call `operation`.
    /// ```
    /// use syrp_audio_wasapi::{WasapiError, WasapiErrorKind};
    /// let e = WasapiError::from_hresult("CoCreateInstance", -1);
    /// assert_eq!(e.kind(), WasapiErrorKind::CallFailed);
    /// ```
    #[must_use]
    pub const fn from_hresult(operation: &'static str, hresult: i32) -> Self {
        // Values from Microsoft's audioclient.h and winerror.h; `com.rs` tests them against
        // the `windows` crate.
        let kind = match hresult as u32 {
            0x8889_000A => WasapiErrorKind::DeviceInUse,
            0x8889_000E => WasapiErrorKind::ExclusiveModeNotAllowed,
            0x8889_0008 => WasapiErrorKind::UnsupportedFormat,
            0x8889_0004 | 0x8889_0026 => WasapiErrorKind::Invalidated,
            0x8889_0010 => WasapiErrorKind::ServiceNotRunning,
            0x8007_0490 => WasapiErrorKind::Contract(DeviceError::NotFound),
            _ => WasapiErrorKind::CallFailed,
        };
        WasapiError {
            kind,
            operation,
            hresult: Some(hresult),
        }
    }

    /// An error with no `HRESULT`.
    pub(crate) const fn new(kind: WasapiErrorKind, operation: &'static str) -> Self {
        WasapiError {
            kind,
            operation,
            hresult: None,
        }
    }

    /// What went wrong.
    /// ```
    /// # use syrp_audio_wasapi::{WasapiError, WasapiErrorKind};
    /// let e = WasapiError::from_hresult("IAudioClient::Initialize", 0x8889_0008_u32 as i32);
    /// assert_eq!(e.kind(), WasapiErrorKind::UnsupportedFormat);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> WasapiErrorKind {
        self.kind
    }

    /// The Windows call or backend step that failed.
    /// ```
    /// # use syrp_audio_wasapi::WasapiError;
    /// assert_eq!(WasapiError::from_hresult("IAudioClient::Start", -1).operation(), "IAudioClient::Start");
    /// ```
    #[must_use]
    pub const fn operation(&self) -> &'static str {
        self.operation
    }

    /// The `HRESULT` of the failed Windows call, or `None` if no Windows call failed.
    /// ```
    /// # use syrp_audio_wasapi::WasapiError;
    /// assert_eq!(WasapiError::from_hresult("IAudioClient::Start", -5).hresult(), Some(-5));
    /// ```
    #[must_use]
    pub const fn hresult(&self) -> Option<i32> {
        self.hresult
    }

    /// The nearest contract error, which is what the `syrp-device-api` traits can report.
    /// It loses the cause: a device in use and a refused format both become
    /// [`DeviceError::UnsupportedSetup`].
    /// ```
    /// # use syrp_audio_wasapi::WasapiError;
    /// use syrp_device_api::DeviceError;
    /// let e = WasapiError::from_hresult("IAudioClient::Start", 0x8889_0004_u32 as i32);
    /// assert_eq!(e.to_device_error(), DeviceError::Disconnected);
    /// ```
    #[must_use]
    pub const fn to_device_error(&self) -> DeviceError {
        match self.kind {
            WasapiErrorKind::Contract(e) => e,
            WasapiErrorKind::Invalidated | WasapiErrorKind::ServiceNotRunning => {
                DeviceError::Disconnected
            }
            WasapiErrorKind::CallFailed
            | WasapiErrorKind::DeviceInUse
            | WasapiErrorKind::ExclusiveModeNotAllowed
            | WasapiErrorKind::UnsupportedFormat
            | WasapiErrorKind::ThreadFailed => DeviceError::UnsupportedSetup,
        }
    }
}

impl fmt::Display for WasapiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match self.kind {
            WasapiErrorKind::CallFailed => "the call failed",
            WasapiErrorKind::DeviceInUse => "the endpoint is in use",
            WasapiErrorKind::ExclusiveModeNotAllowed => "exclusive mode is turned off",
            WasapiErrorKind::UnsupportedFormat => "the format is not supported",
            WasapiErrorKind::Invalidated => "the endpoint was unplugged or reconfigured",
            WasapiErrorKind::ServiceNotRunning => "the Windows audio service is not running",
            WasapiErrorKind::ThreadFailed => "a backend thread could not be started",
            WasapiErrorKind::Contract(e) => return write!(f, "{}: {e}", self.operation),
        };
        write!(f, "{}: {what}", self.operation)?;
        match self.hresult {
            Some(hr) => write!(f, " (HRESULT {hr:#010X})"),
            None => Ok(()),
        }
    }
}

impl std::error::Error for WasapiError {}

impl From<WasapiError> for DeviceError {
    fn from(e: WasapiError) -> Self {
        e.to_device_error()
    }
}

impl Diagnostic for WasapiError {
    fn code(&self) -> ErrorCode {
        match self.kind {
            WasapiErrorKind::CallFailed => ErrorCode::new("SYRP-DEVICE-0200"),
            WasapiErrorKind::DeviceInUse => ErrorCode::new("SYRP-DEVICE-0201"),
            WasapiErrorKind::ExclusiveModeNotAllowed => ErrorCode::new("SYRP-DEVICE-0202"),
            WasapiErrorKind::UnsupportedFormat => ErrorCode::new("SYRP-DEVICE-0203"),
            WasapiErrorKind::Invalidated => ErrorCode::new("SYRP-DEVICE-0204"),
            WasapiErrorKind::ServiceNotRunning => ErrorCode::new("SYRP-DEVICE-0205"),
            WasapiErrorKind::ThreadFailed => ErrorCode::new("SYRP-DEVICE-0206"),
            WasapiErrorKind::Contract(e) => e.code(),
        }
    }

    fn hint(&self) -> Option<Cow<'static, str>> {
        let hint = match self.kind {
            WasapiErrorKind::DeviceInUse => {
                "close the app that holds the device, or use a shared mode"
            }
            WasapiErrorKind::ExclusiveModeNotAllowed => {
                "allow exclusive control in the device's advanced sound settings, or use a shared mode"
            }
            WasapiErrorKind::ServiceNotRunning => "start the Windows Audio service",
            _ => return None,
        };
        Some(Cow::Borrowed(hint))
    }
}
