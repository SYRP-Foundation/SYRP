// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The ASIO audio backend for Windows (master plan §6), implementing the `syrp-device-api`
//! contract.
//!
//! Every build lists the installed drivers. Using one will need the `asio-sdk` cargo feature,
//! which is the next increment, and the user's own copy of Steinberg's ASIO SDK. Syrp does not
//! contain or download any part of the SDK; see the crate's `AGENTS.md`.
//!
//! ```
//! use syrp_audio_asio::AsioDeviceType;
//! use syrp_device_api::AudioDeviceType;
//! use syrp_loop_api::{ManualLoop, MessageLoop};
//! let ty = AsioDeviceType::new(ManualLoop::new().task_sender());
//! println!("{} ASIO drivers", ty.devices().len());
//! ```

// Nothing calls the host from a driver until the `asio-sdk` feature arrives; tests use a mock.
#![allow(dead_code)]

mod caps;
mod catalog;
mod device;
mod device_type;
mod driver;
mod error;
mod host;
mod sample;
#[cfg(test)]
mod tests;

pub use device::AsioDevice;
pub use device_type::AsioDeviceType;
pub use error::{AsioError, AsioErrorKind};
