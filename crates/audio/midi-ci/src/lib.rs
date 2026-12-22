// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! MIDI Capability Inquiry (MIDI-CI) for Syrp (master plan §4.2, layer L3), in the role of
//! JUCE's `juce_midi_ci` module.
//!
//! MIDI-CI lets two devices with a connection in both directions find each other and agree on
//! features. Its messages are Universal System Exclusive messages. This crate works on whole
//! SysEx payloads and never touches a port, so it is deterministic and needs no hardware.
//! It follows the public MIDI-CI 1.2 specification (M2-101-UM).
//!
//! - [`message`]: [`Muid`] and the other parts of a message [`Header`].
//! - [`encoding`]: the 7-bit encodings that message fields and property bodies use.
//!
//! ```
//! use syrp_midi_ci::Encoding;
//! let sent = Encoding::Mcoded7.encode(&[0xF0, 0x01])?;
//! assert!(sent.iter().all(|&byte| byte < 0x80));
//! assert_eq!(Encoding::Mcoded7.decode(&sent, 1024)?, [0xF0, 0x01]);
//! # Ok::<(), syrp_midi_ci::MidiCiError>(())
//! ```

pub mod encoding;
mod error;
pub mod message;

pub use encoding::Encoding;
pub use error::MidiCiError;
pub use message::{ChannelAddress, ChannelInGroup, Header, Muid};
