// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The Linux ALSA audio backend (master plan §6), implementing the `syrp-device-api` traits
//! over the system's alsa-lib.
//!
//! - [`AlsaDeviceType`] lists sound-card devices and system-wide PCM plugins and creates
//!   [`AlsaDevice`]s. Reporting cards that come and go follows (see `AGENTS.md`).
//! - [`AlsaDevice`] negotiates a setup, then runs the callback on its own real-time thread and
//!   recovers from xruns and suspends.
//! - [`AlsaError`] keeps the errno that the contract's `DeviceError` has no room for.
//!
//! The backend exists only on Linux. On other systems the crate has [`AlsaError`] and the
//! OS-neutral logic behind it, which is tested there against a mock PCM.
#![cfg_attr(
    not(target_os = "linux"),
    doc = "\n[`AlsaDeviceType`]: https://syrp-foundation.github.io/SYRP/\n[`AlsaDevice`]: https://syrp-foundation.github.io/SYRP/"
)]
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

mod device;
mod device_type;
mod engine;
mod error;
mod fifo;
mod list;
mod negotiate;
mod pcm;

#[cfg(target_os = "linux")]
mod linux;

pub use error::AlsaError;
#[cfg(target_os = "linux")]
pub use linux::{AlsaDevice, AlsaDeviceType};

#[cfg(test)]
mod tests;
