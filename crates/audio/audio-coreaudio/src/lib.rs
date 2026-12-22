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
//!
//! Open a device with a rate, a buffer size and channel masks, then start a callback:
//! ```no_run
//! use syrp_audio_api::{AudioBlock, AudioBlockMut};
//! use syrp_audio_coreaudio::CoreAudioDeviceType;
//! use syrp_device_api::{
//!     AudioDevice, AudioDeviceSetup, AudioDeviceType, ChannelMask, DeviceError, DeviceRtCtx,
//! };
//! let backend = CoreAudioDeviceType::new()?;
//! let id = backend.default_device().ok_or(DeviceError::NotFound)?;
//! let mut device = backend.try_create(&id)?;
//! device.try_open(&AudioDeviceSetup::new(48e3, 256).with_outputs(ChannelMask::first(2)))?;
//! device.try_start(Box::new(
//!     |_: AudioBlock<'_, f32>, mut out: AudioBlockMut<'_, f32>, _: &mut DeviceRtCtx<'_>| {
//!         out.fill(0.0); // the next block goes here; never allocate, lock or block
//!     },
//! ))?;
//! std::thread::sleep(std::time::Duration::from_secs(1));
//! device.stop();
//! # Ok::<(), syrp_audio_coreaudio::CoreAudioError>(())
//! ```

// Only macOS can construct a backend, so elsewhere most of the logic is reached by tests alone.
#![cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]

mod caps;
mod device;
mod device_type;
mod duplex;
mod error;
mod hal;
mod io;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(test)]
mod mock;
mod negotiate;
mod session;
#[cfg(test)]
mod tests;
mod watch;
mod xruns;

pub use device::CoreAudioDevice;
pub use device_type::CoreAudioDeviceType;
pub use error::CoreAudioError;
