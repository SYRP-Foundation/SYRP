// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The ALSA MIDI backend for Syrp (master plan §6): MIDI devices on Linux.
#![cfg_attr(
    target_os = "linux",
    doc = "[`AlsaMidiDeviceType`] implements the device contract over the ALSA sequencer,\n\
           and opens MIDI 2.0 endpoints where the kernel and alsa-lib know them."
)]
//!
//! The device type exists only on Linux. [`AlsaMidiError`] and the parts that need no alsa-lib
//! (event conversion, device ids, the port list) build and are tested on every OS.

#[cfg(any(target_os = "linux", test))]
mod backend;
mod error;
#[cfg(any(target_os = "linux", test))]
mod event;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(target_os = "linux", test))]
mod ports;
#[cfg(test)]
mod tests;
mod ump;

pub use error::AlsaMidiError;
#[cfg(target_os = "linux")]
pub use linux::{AlsaMidiDeviceType, UmpInput, UmpInputCallback, UmpOutput, VirtualUmpEndpoint};
pub use ump::{
    UmpDeviceIdentity, UmpDirection, UmpEndpointDetails, UmpEndpointInfo, UmpFunctionBlock,
    UmpProtocol,
};
