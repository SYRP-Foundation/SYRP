// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Audio device management for Syrp (WP-2.2-06): what an app uses to open an audio device,
//! whatever the platform.
//!
//! - [`AudioDeviceManager`] opens a device from any registered backend and changes its
//!   settings.
//! - [`DeviceSetup`] names a device and how to open it.
//!
//! The crate knows only the traits of [`syrp_device_api`]. The app, or the `syrp` facade,
//! registers the platform's backends.
//!
//! ```
//! use syrp_device_api::fake::{FakeAudioDeviceType, FakeAudioSpec};
//! use syrp_devices::{AudioDeviceManager, DeviceSetup};
//! use syrp_loop_api::{ManualLoop, MessageLoop};
//! let backend = FakeAudioDeviceType::new(); // an app registers the platform's backends
//! backend.add_device(FakeAudioSpec::new("Speakers", 0, 2));
//!
//! let lp = ManualLoop::new();
//! lp.with_token(|mt| {
//!     let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
//!     manager.add_device_type(mt, Box::new(backend))?;
//!     let id = manager.device_types(mt)[0].default_device();
//!     manager.set_audio_device_setup(mt, &DeviceSetup::default().with_device(id), true)?;
//!     assert!(manager.current_device(mt).is_some_and(|device| device.is_running()));
//!     Ok::<(), syrp_devices::DevicesError>(())
//! })?;
//! # Ok::<(), syrp_devices::DevicesError>(())
//! ```

mod error;
mod manager;
mod setup;

pub use error::DevicesError;
pub use manager::AudioDeviceManager;
pub use setup::DeviceSetup;
