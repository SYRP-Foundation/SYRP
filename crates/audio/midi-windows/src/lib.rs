// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Syrp's Windows MIDI backends (master plan §6), implementing the MIDI traits of
//! `syrp-device-api`.
//!
//! Two device types, on Windows only:
//!
//! - `MidiServicesDeviceType` uses Windows MIDI Services (Windows 11 25H2 or later). Prefer it
//!   when its `is_available` returns true: several apps can share a port, a port can be used
//!   from its own callback, and timestamps are finer.
//! - `WinMmDeviceType` uses WinMM, which every version of Windows has.
//!
//! Offer the ports of one of them, not of both, as most devices appear in each.
//!
//! The port logic (packing, the SysEx buffer cycle, timestamps, naming and hot-plug) is plain
//! Rust behind private driver traits, so it builds and is tested on every OS; on Linux and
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
mod endpoints;
mod error;
mod input;
#[cfg(windows)]
mod midi2;
#[cfg(windows)]
mod midi_services;
mod ports;
mod services;
mod ump;
mod ump_info;
mod ump_ports;
#[cfg(windows)]
mod winmm;

#[cfg(test)]
mod mock;
#[cfg(test)]
mod tests;

pub use error::WindowsMidiError;
#[cfg(windows)]
pub use midi_services::MidiServicesDeviceType;
pub use ump_info::{
    UmpDeviceIdentity, UmpDirection, UmpEndpointDetails, UmpEndpointInfo, UmpFunctionBlock,
    UmpProtocol,
};
#[cfg(windows)]
pub use ump_ports::{UmpInput, UmpInputCallback, UmpOutput, VirtualUmpEndpoint};
#[cfg(windows)]
pub use winmm::WinMmDeviceType;
