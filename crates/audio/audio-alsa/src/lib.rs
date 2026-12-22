// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The Linux ALSA audio backend (master plan §6), implementing the `syrp-device-api` traits
//! over the system's alsa-lib.
//!
//! So far this holds the OS-neutral half: [`AlsaError`], the seam to alsa-lib, the device list
//! and setup negotiation, tested against a mock PCM. The stream loop, the alsa-lib binding and
//! the public device types follow (see `AGENTS.md`).
// Nothing public uses the device logic until the device types land.
#![allow(dead_code)]

mod error;
mod list;
mod negotiate;
mod pcm;

pub use error::AlsaError;

#[cfg(test)]
mod tests;
