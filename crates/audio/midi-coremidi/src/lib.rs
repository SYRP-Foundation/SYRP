// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The CoreMIDI backend for Syrp (master plan §6): MIDI devices on macOS and iOS.
//!
//! The device type itself arrives with the next increment. This one is the OS-neutral core.
//!
//! CoreMIDI's current API carries Universal MIDI Packets, so messages are converted on the way
//! in ([`UmpDecoder`]) and out ([`encode_message`]), and its host clock is converted to seconds
//! ([`HostClock`]). Those parts, and [`CoreMidiError`], are plain Rust and exist on every OS.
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

mod clock;
mod codec;
mod error;
// Only its tests use it until the CoreMIDI ports arrive in the next increment.
#[cfg(test)]
mod event_list;

pub use clock::HostClock;
pub use codec::{MAX_SYSEX_BYTES, UmpDecoder, encode_message};
pub use error::CoreMidiError;
