//! The Syrp CoreAudio backend for macOS (master plan §6).
//!
//! [`CoreAudioDeviceType`] implements `syrp-device-api`'s `AudioDeviceType` on the HAL's
//! audio-object property API. The device logic sits behind a private seam, so it is
//! compiled and tested on every OS; only macOS can construct a [`CoreAudioDeviceType`].
//!
//! ```
//! use syrp_audio_coreaudio::CoreAudioDeviceType;
//! use syrp_device_api::AudioDeviceType;
//! if let Ok(backend) = CoreAudioDeviceType::new() {
//!     for info in backend.devices() {
//!         println!("{} ({})", info.name(), info.id());
//!     }
//! }
//! ```

// Only macOS can construct a backend, so elsewhere most of the logic is reached by tests alone.
#![cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]

mod caps;
mod device;
mod device_type;
mod error;
mod hal;
mod io;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(test)]
mod mock;
mod negotiate;
#[cfg(test)]
mod tests;

pub use device::CoreAudioDevice;
pub use device_type::CoreAudioDeviceType;
pub use error::CoreAudioError;
