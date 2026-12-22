// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The WASAPI audio backend for Windows (master plan §6), implementing the `syrp-device-api`
//! contract for the three device modes of [`WasapiMode`].
//!
//! On Windows, `WasapiDeviceType::new(mode)` lists endpoints and creates devices. On other
//! systems only [`WasapiMode`] and [`WasapiError`] are public; the device logic is still
//! compiled there, so its tests run on every OS against a mock endpoint.
//!
//! # Threads and COM
//! COM is never initialised on a caller's thread, so the types work from any thread, including
//! one that lives in a single-threaded apartment. Two kinds of thread, both started here, join
//! the multithreaded apartment first and leave it last:
//! - `syrp-wasapi-query`, a short-lived one for each group of endpoint queries;
//! - `syrp-wasapi-audio`, one per open device, registered with MMCSS as "Pro Audio". It opens
//!   the stream, calls the callback between start and stop, and closes the stream.
//!
//! ```
//! use syrp_audio_wasapi::WasapiMode;
//! assert_eq!(WasapiMode::Exclusive.type_name(), "WASAPI exclusive");
//! ```

// Only the Windows backend uses all of the device logic; elsewhere it is there for its tests.
#![cfg_attr(not(windows), allow(dead_code))]

mod caps;
#[cfg(windows)]
mod com;
#[cfg(windows)]
mod com_stream;
#[cfg(windows)]
mod com_watch;
mod convert;
mod device;
#[cfg(test)]
mod device_tests;
#[cfg(test)]
mod duplex_tests;
mod endpoint;
mod engine;
#[cfg(test)]
mod engine_tests;
mod error;
mod fifo;
mod format;
#[cfg(test)]
mod mock;
#[cfg(windows)]
mod public;
mod session;
#[cfg(test)]
mod session_tests;
#[cfg(test)]
mod tests;
mod watch;
#[cfg(test)]
mod watch_tests;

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
