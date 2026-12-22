// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Audio device management for Syrp (WP-2.2-06): what an app uses to open an audio device and
//! play through it, whatever the platform.
//!
//! - [`AudioDeviceManager`] opens a device from any registered backend, runs the app's audio
//!   callbacks on it, and follows it through changes of settings and hot-plugging.
//! - [`DeviceSetup`] names a device and how to open it.
//!
//! The crate knows only the traits of [`syrp_device_api`]. The app, or the `syrp` facade,
//! registers the platform's backends.
//!
//! ```
//! use syrp_audio_api::{AudioBlock, AudioBlockMut};
//! use syrp_device_api::DeviceRtCtx;
//! use syrp_device_api::fake::{FakeAudioDeviceType, FakeAudioSpec};
//! use syrp_devices::AudioDeviceManager;
//! use syrp_loop_api::{ManualLoop, MessageLoop};
//! let backend = FakeAudioDeviceType::new(); // an app registers the platform's backends
//! backend.add_device(FakeAudioSpec::new("Speakers", 0, 2));
//!
//! let lp = ManualLoop::new();
//! lp.with_token(|mt| {
//!     let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
//!     manager.add_device_type(mt, Box::new(backend))?;
//!     manager.add_audio_callback(
//!         mt,
//!         Box::new(|_: AudioBlock<'_, f32>, mut out: AudioBlockMut<'_, f32>, _: &mut DeviceRtCtx<'_>| {
//!             out.fill(0.0);
//!         }),
//!     );
//!     manager.initialise(mt, 0, 2, true, None, None)?;
//!     assert!(manager.current_device(mt).is_some_and(|device| device.is_running()));
//!     Ok::<(), syrp_devices::DevicesError>(())
//! })?;
//! # Ok::<(), syrp_devices::DevicesError>(())
//! ```

mod error;
mod manager;
mod mixer;
mod monitor;
mod setup;
mod wildcard;

pub use error::DevicesError;
pub use manager::AudioDeviceManager;
pub use mixer::CallbackId;
pub use monitor::LevelMeter;
pub use setup::DeviceSetup;
