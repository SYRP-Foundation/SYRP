// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`AsioError`]: a failed driver call with the driver's code, or a contract error.

use std::borrow::Cow;
use std::fmt;

use syrp_device_api::DeviceError;
use syrp_error::{Diagnostic, ErrorCode};

/// What went wrong in an [`AsioError`].
/// ```
/// use syrp_audio_asio::AsioErrorKind;
/// assert_ne!(AsioErrorKind::BuiltWithoutSdk, AsioErrorKind::DeviceInUse);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AsioErrorKind {
    /// The crate was built without the `asio-sdk` feature, so it can list drivers but not load
    /// them (`SYRP-DEVICE-0300`).
    BuiltWithoutSdk,
    /// Windows could not load the driver (`SYRP-DEVICE-0301`). The code is an `HRESULT`.
    LoadFailed,
    /// The driver loaded but refused to initialise (`SYRP-DEVICE-0302`).
    InitFailed,
    /// A driver call returned an error (`SYRP-DEVICE-0303`).
    CallFailed,
    /// The driver found no hardware (`SYRP-DEVICE-0304`).
    HardwareMissing,
    /// Another ASIO device is open in this process (`SYRP-DEVICE-0305`).
    DeviceInUse,
    /// A channel uses a sample type this backend cannot convert (`SYRP-DEVICE-0306`).
    UnsupportedSampleType,
    /// The driver reported something impossible, such as a negative buffer size or a missing
    /// buffer (`SYRP-DEVICE-0307`).
    InvalidReport,
    /// A thread of this crate could not be started, or has ended (`SYRP-DEVICE-0308`).
    ThreadFailed,
    /// The request broke the device contract; no driver call failed. Carries the contract's
    /// own code.
    Contract(DeviceError),
}

/// An error from the ASIO backend: its [`kind`](Self::kind), the operation that failed and the
/// code the driver returned, if a driver call failed.
///
/// Inherent methods return it. The `syrp-device-api` trait methods return the nearest
/// [`DeviceError`] instead, through [`to_device_error`](Self::to_device_error).
/// ```
/// use syrp_audio_asio::{AsioError, AsioErrorKind};
/// fn advice(e: &AsioError) -> String {
///     match e.kind() {
///         AsioErrorKind::DeviceInUse => "close the other ASIO device".into(),
///         _ => e.to_string(),
///     }
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AsioError {
    kind: AsioErrorKind,
    operation: &'static str,
    code: Option<i32>,
}

impl AsioError {
    /// An error with no driver code.
    pub(crate) const fn new(kind: AsioErrorKind, operation: &'static str) -> Self {
        AsioError {
            kind,
            operation,
            code: None,
        }
    }

    /// An error with the code the driver (or, for a failed load, Windows) returned.
    #[cfg(any(test, all(windows, feature = "asio-sdk")))]
    pub(crate) const fn with_code(kind: AsioErrorKind, operation: &'static str, code: i32) -> Self {
        AsioError {
            kind,
            operation,
            code: Some(code),
        }
    }

    /// A contract error raised by `operation`.
    pub(crate) const fn contract(error: DeviceError, operation: &'static str) -> Self {
        Self::new(AsioErrorKind::Contract(error), operation)
    }

    /// What went wrong.
    /// ```
    /// use syrp_audio_asio::{AsioError, AsioErrorKind};
    /// fn needs_sdk(e: &AsioError) -> bool {
    ///     e.kind() == AsioErrorKind::BuiltWithoutSdk
    /// }
    /// ```
    #[must_use]
    pub const fn kind(&self) -> AsioErrorKind {
        self.kind
    }

    /// The driver call or backend step that failed.
    /// ```
    /// fn log(e: &syrp_audio_asio::AsioError) {
    ///     eprintln!("{} failed", e.operation());
    /// }
    /// ```
    #[must_use]
    pub const fn operation(&self) -> &'static str {
        self.operation
    }

    /// The code the driver returned, or for [`AsioErrorKind::LoadFailed`] the `HRESULT`.
    /// `None` if no driver call failed.
    /// ```
    /// fn log(e: &syrp_audio_asio::AsioError) {
    ///     if let Some(code) = e.driver_code() {
    ///         eprintln!("the driver said {code}");
    ///     }
    /// }
    /// ```
    #[must_use]
    pub const fn driver_code(&self) -> Option<i32> {
        self.code
    }

    /// The nearest contract error, which is what the `syrp-device-api` traits can report. It
    /// loses the cause: every kind without a closer match becomes
    /// [`DeviceError::UnsupportedSetup`].
    /// ```
    /// use syrp_device_api::DeviceError;
    /// fn is_gone(e: &syrp_audio_asio::AsioError) -> bool {
    ///     e.to_device_error() == DeviceError::Disconnected
    /// }
    /// ```
    #[must_use]
    pub const fn to_device_error(&self) -> DeviceError {
        match self.kind {
            AsioErrorKind::Contract(e) => e,
            AsioErrorKind::HardwareMissing => DeviceError::Disconnected,
            AsioErrorKind::BuiltWithoutSdk
            | AsioErrorKind::LoadFailed
            | AsioErrorKind::InitFailed
            | AsioErrorKind::CallFailed
            | AsioErrorKind::DeviceInUse
            | AsioErrorKind::UnsupportedSampleType
            | AsioErrorKind::InvalidReport
            | AsioErrorKind::ThreadFailed => DeviceError::UnsupportedSetup,
        }
    }
}

impl fmt::Display for AsioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match self.kind {
            AsioErrorKind::BuiltWithoutSdk => "syrp-audio-asio was built without the ASIO SDK",
            AsioErrorKind::LoadFailed => "the driver could not be loaded",
            AsioErrorKind::InitFailed => "the driver did not initialise",
            AsioErrorKind::CallFailed => "the driver returned an error",
            AsioErrorKind::HardwareMissing => "the driver found no hardware",
            AsioErrorKind::DeviceInUse => "another ASIO device is open",
            AsioErrorKind::UnsupportedSampleType => "the sample type is not supported",
            AsioErrorKind::InvalidReport => "the driver reported an impossible value",
            AsioErrorKind::ThreadFailed => "a backend thread is not running",
            AsioErrorKind::Contract(e) => return write!(f, "{}: {e}", self.operation),
        };
        write!(f, "{}: {what}", self.operation)?;
        match (self.kind, self.code) {
            (AsioErrorKind::LoadFailed, Some(code)) => write!(f, " (HRESULT {code:#010X})"),
            (_, Some(code)) => write!(f, " (ASIO error {code})"),
            (_, None) => Ok(()),
        }
    }
}

impl std::error::Error for AsioError {}

impl From<AsioError> for DeviceError {
    fn from(e: AsioError) -> Self {
        e.to_device_error()
    }
}

impl Diagnostic for AsioError {
    fn code(&self) -> ErrorCode {
        match self.kind {
            AsioErrorKind::BuiltWithoutSdk => ErrorCode::new("SYRP-DEVICE-0300"),
            AsioErrorKind::LoadFailed => ErrorCode::new("SYRP-DEVICE-0301"),
            AsioErrorKind::InitFailed => ErrorCode::new("SYRP-DEVICE-0302"),
            AsioErrorKind::CallFailed => ErrorCode::new("SYRP-DEVICE-0303"),
            AsioErrorKind::HardwareMissing => ErrorCode::new("SYRP-DEVICE-0304"),
            AsioErrorKind::DeviceInUse => ErrorCode::new("SYRP-DEVICE-0305"),
            AsioErrorKind::UnsupportedSampleType => ErrorCode::new("SYRP-DEVICE-0306"),
            AsioErrorKind::InvalidReport => ErrorCode::new("SYRP-DEVICE-0307"),
            AsioErrorKind::ThreadFailed => ErrorCode::new("SYRP-DEVICE-0308"),
            AsioErrorKind::Contract(e) => e.code(),
        }
    }

    fn hint(&self) -> Option<Cow<'static, str>> {
        let hint = match self.kind {
            AsioErrorKind::BuiltWithoutSdk => {
                "get the ASIO SDK from Steinberg, set SYRP_ASIO_SDK_DIR to it and build with the asio-sdk feature"
            }
            AsioErrorKind::DeviceInUse => "close the other ASIO device first",
            AsioErrorKind::HardwareMissing => "connect the interface and switch it on",
            _ => return None,
        };
        Some(Cow::Borrowed(hint))
    }
}
