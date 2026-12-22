// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The CoreMIDI backend for Syrp (master plan §6): MIDI devices on macOS and iOS.
//!
//! On Apple platforms `CoreMidiDeviceType` implements
//! [`MidiDeviceType`](syrp_device_api::MidiDeviceType): inputs are CoreMIDI sources, outputs
//! are CoreMIDI destinations, and hot-plug changes reach a
//! [`DeviceChangeNotifier`](syrp_device_api::DeviceChangeNotifier).
//!
//! CoreMIDI's current API carries Universal MIDI Packets, so messages are converted on the way
//! in ([`UmpDecoder`]) and out ([`encode_message`]), and its host clock is converted to seconds
//! ([`HostClock`]). Those parts, and [`CoreMidiError`], are plain Rust and exist on every OS.
//! On Linux and Windows they are all this crate contains.
//!
//! ```
//! use syrp_midi::MidiMessage;
//! use syrp_midi_coremidi::{UmpDecoder, encode_message};
//! let sent = MidiMessage::sysex(&[1, 2, 3, 4, 5, 6, 7, 8])?;
//! let mut words = Vec::new();
//! encode_message(&sent, |packet| words.extend_from_slice(packet.words()))?;
//! let mut received = Vec::new();
//! UmpDecoder::new().feed(&words, 0.0, |m| received.push(m.clone()))?;
//! assert_eq!(received, [sent]);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod apple;
mod clock;
mod codec;
mod error;
#[cfg(any(target_os = "macos", target_os = "ios", test))]
mod event_list;
#[cfg(any(target_os = "macos", target_os = "ios", test))]
mod registry;
mod ump;

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub use apple::{CoreMidiDeviceType, UmpInput, UmpInputCallback, UmpOutput, VirtualUmpEndpoint};
pub use clock::HostClock;
pub use codec::{MAX_SYSEX_BYTES, UmpDecoder, encode_message};
pub use error::CoreMidiError;
pub use ump::{
    UmpDeviceIdentity, UmpDirection, UmpEndpointDetails, UmpEndpointInfo, UmpFunctionBlock,
    UmpProtocol,
};
