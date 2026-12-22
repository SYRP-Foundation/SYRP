// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The WASAPI audio backend for Windows (master plan §6), implementing the `syrp-device-api`
//! contract for the three device modes of [`WasapiMode`].
//!
//! On Windows, `WasapiDeviceType::new(mode)` lists endpoints and creates devices. On other
//! systems only [`WasapiMode`] and [`WasapiError`] are public; the device logic is still
//! compiled there, so its tests run on every OS against a mock endpoint.
//!
//! # Threads and COM
//! COM is never initialised on a caller's thread. Every endpoint query runs on a short-lived
//! thread of this crate that joins the multithreaded apartment first and leaves it last, so
//! the types work from any thread, including one that lives in a single-threaded apartment.
//!
//! ```
//! use syrp_audio_wasapi::WasapiMode;
//! assert_eq!(WasapiMode::Exclusive.type_name(), "WASAPI exclusive");
//! ```

// The processing loop is used by the next increment of WP-2.2-08, which opens streams.
#![allow(dead_code)]

mod caps;
#[cfg(windows)]
mod com;
mod convert;
mod device;
#[cfg(test)]
mod device_tests;
mod endpoint;
mod engine;
#[cfg(test)]
mod engine_tests;
mod error;
mod format;
#[cfg(test)]
mod mock;
#[cfg(windows)]
mod public;
#[cfg(test)]
mod tests;

/// Aborts the tests if the processing loop allocates inside `syrp_rt::no_alloc`.
#[cfg(test)]
#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

pub use error::{WasapiError, WasapiErrorKind};
#[cfg(windows)]
pub use public::{WasapiDevice, WasapiDeviceType};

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
