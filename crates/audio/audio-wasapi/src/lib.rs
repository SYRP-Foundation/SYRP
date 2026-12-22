// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The WASAPI audio backend for Windows (master plan §6), implementing the `syrp-device-api`
//! contract for the three device modes of [`WasapiMode`].
//!
//! This first increment has the modes, the error type and the logic that decides which sample
//! rates and buffer sizes each mode offers. The device type and its Windows implementation
//! follow. The logic is compiled on every OS and tested there against a mock endpoint.
//!
//! ```
//! use syrp_audio_wasapi::WasapiMode;
//! assert_eq!(WasapiMode::Exclusive.type_name(), "WASAPI exclusive");
//! ```

// The device type that uses this logic is the next increment of WP-2.2-08.
#![allow(dead_code)]

mod caps;
mod endpoint;
mod error;
mod format;
#[cfg(test)]
mod mock;
#[cfg(test)]
mod tests;

pub use error::{WasapiError, WasapiErrorKind};

/// How a device type uses its endpoints.
///
/// The three modes are the ones JUCE's documentation lists for its WASAPI device type.
/// ```
/// use syrp_audio_wasapi::WasapiMode;
/// assert_eq!(WasapiMode::default(), WasapiMode::Shared);
/// ```
#[doc(alias = "WASAPIDeviceMode")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum WasapiMode {
    /// Streams go through the Windows audio engine, at its default period, beside other apps.
    #[default]
    Shared,
    /// The stream owns the endpoint; no other app can use it meanwhile.
    Exclusive,
    /// Shared with other apps, at a period chosen from the engine's low-latency range.
    SharedLowLatency,
}

impl WasapiMode {
    /// The name the mode's device type reports. JUCE's documentation names the modes but not
    /// their device types, so the wording is Syrp's choice.
    /// ```
    /// use syrp_audio_wasapi::WasapiMode;
    /// assert_eq!(WasapiMode::Shared.type_name(), "WASAPI shared");
    /// ```
    #[must_use]
    pub const fn type_name(self) -> &'static str {
        match self {
            WasapiMode::Shared => "WASAPI shared",
            WasapiMode::Exclusive => "WASAPI exclusive",
            WasapiMode::SharedLowLatency => "WASAPI shared low-latency",
        }
    }
}
