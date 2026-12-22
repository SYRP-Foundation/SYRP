// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Syrp's Windows MIDI backends (master plan §6), implementing the MIDI traits of
//! `syrp-device-api`.
//!
//! So far this is the port logic for WinMM (short-message packing, the SysEx buffer cycle,
//! timestamps, naming and hot-plug): plain Rust behind a private driver trait, so it builds
//! and is tested on every OS. The WinMM driver itself comes next; until then the only public
//! item is [`WindowsMidiError`].
//!
//! ```
//! use syrp_error::Diagnostic;
//! use syrp_midi_windows::WindowsMidiError;
//! assert_eq!(WindowsMidiError::NotSendable.code().as_str(), "SYRP-DEVICE-0804");
//! ```
// Only the tests drive the core until the WinMM driver lands (WP-2.2-13, B2).
#![allow(dead_code)]

mod backend;
mod codec;
mod driver;
mod error;
mod input;
mod ports;

#[cfg(test)]
mod mock;
#[cfg(test)]
mod tests;

pub use error::WindowsMidiError;
