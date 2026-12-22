// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Syrp's Windows MIDI backends (master plan §6), implementing the MIDI traits of
//! `syrp-device-api`.
//!
//! `WinMmDeviceType` (Windows only) drives MIDI 1.0 ports through WinMM. The port logic
//! (short-message packing, the SysEx buffer cycle, timestamps, naming and hot-plug) is plain
//! Rust behind a private driver trait, so it builds and is tested on every OS; on Linux and
//! macOS the only public item is [`WindowsMidiError`].
//!
//! ```
//! use syrp_error::Diagnostic;
//! use syrp_midi_windows::WindowsMidiError;
//! assert_eq!(WindowsMidiError::NotSendable.code().as_str(), "SYRP-DEVICE-0804");
//! ```
// Off Windows only the tests drive the core.
#![cfg_attr(not(windows), allow(dead_code))]

mod backend;
mod codec;
mod driver;
#[allow(dead_code)] // as for `ump`
mod endpoints;
mod error;
mod input;
#[cfg(windows)]
mod midi2;
mod ports;
#[allow(dead_code)] // as for `ump`
mod services;
// Nothing uses these two until the Windows MIDI Services driver lands (WP-2.2-13, B3).
#[allow(dead_code)]
mod ump;
#[cfg(windows)]
mod winmm;

#[cfg(test)]
mod mock;
#[cfg(test)]
mod tests;

pub use error::WindowsMidiError;
#[cfg(windows)]
pub use winmm::WinMmDeviceType;
