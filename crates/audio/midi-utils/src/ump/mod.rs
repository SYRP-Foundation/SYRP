// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! MIDI 1.0 and MIDI 2.0 protocol translation over `syrp_midi`'s Universal MIDI Packets.
//!
//! - [`scale_up`] and [`scale_down`]: min-centre-max value scaling.
//! - [`Midi1ToMidi2Translator`]: MIDI 1.0 channel voice packets (message type 2) to MIDI 2.0
//!   channel voice packets (message type 4).
//! - [`midi2_to_midi1`]: the stateless reverse.
//! - [`BytestreamToUmpDispatcher`], [`U32ToUmpDispatcher`] and [`ToBytestreamDispatcher`]:
//!   byte and word streams to packets for a [`Receiver`], and packets to MIDI 1.0 bytes for a
//!   [`ByteReceiver`].
//!
//! The rules are those of the MIDI Association's UMP and MIDI 2.0 Protocol specification
//! (M2-104-UM) and its default translation. Where that text leaves a case open, the item's
//! documentation says what Syrp chose. Everything here is RT-safe: only the
//! dispatchers' constructors allocate, and nothing locks or blocks.
//!
//! ```
//! use syrp_midi::UmpPacket;
//! use syrp_midi_utils::ump::{Midi1ToMidi2Translator, midi2_to_midi1};
//! let on = UmpPacket::midi1_channel_voice(0, 0x90, 60, 100)?;
//! let mut up = Midi1ToMidi2Translator::new();
//! let mut back = Vec::new();
//! up.translate(on, |p| midi2_to_midi1(p, |q| back.push(q)));
//! assert_eq!(back, [on]);
//! # Ok::<(), syrp_midi::MidiError>(())
//! ```

mod dispatch;
mod scale;
mod translate;

pub use dispatch::{
    ByteReceiver, BytestreamToUmpDispatcher, MidiProtocol, Receiver, ToBytestreamDispatcher,
    U32ToUmpDispatcher, UmpError,
};
pub use scale::{scale_down, scale_up};
pub use translate::{Midi1ToMidi2Translator, midi2_to_midi1};
