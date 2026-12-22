// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The Linux ALSA audio backend (master plan §6), implementing the `syrp-device-api` traits
//! over the system's alsa-lib.
//!
//! So far this holds [`AlsaError`], the device logic (tested against a mock PCM) and the alsa-lib
//! binding of one PCM. Card listing, hot-plug and the public device types follow (see
//! `AGENTS.md`).
// Nothing public uses the device logic until the device types land.
#![allow(dead_code)]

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

#[cfg(test)]
mod tests;
