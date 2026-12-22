// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! MIDI Capability Inquiry (MIDI-CI) for Syrp (master plan §4.2, layer L3), in the role of
//! JUCE's `juce_midi_ci` module.
//!
//! MIDI-CI lets two devices with a connection in both directions find each other and agree on
//! features. Its messages are Universal System Exclusive messages. This crate works on whole
//! SysEx payloads and never touches a port, so it is deterministic and needs no hardware.
//! It follows the public MIDI-CI 1.2 specification (M2-101-UM).
//!
//! - [`device`]: [`Device`], which finds other devices and answers them.
//! - [`message`]: [`Message`], the MIDI-CI messages, with their parser and writer.
//! - [`profile`]: the states of profiles, and the trait that decides about them.
//! - [`property`]: property exchange: headers, results and the trait that answers requests.
//! - [`subscription`]: hearing of the changes of a resource.
//! - [`encoding`]: the 7-bit encodings that message fields and property bodies use.
//!
//! ```
//! use syrp_midi_ci::{ChannelInGroup, Header, Message, Muid};
//! let header = Header::new(ChannelInGroup::WHOLE_BLOCK, Muid::new(1)?, Muid::BROADCAST);
//! let mut bytes = Vec::new();
//! Message::InvalidateMuid { target: Muid::new(2)? }.write(&header, &mut bytes)?;
//! assert_eq!(bytes[..5], [0x7E, 0x7F, 0x0D, 0x7E, 0x02]);
//! assert_eq!(Message::parse(&bytes)?.header, header);
//! # Ok::<(), syrp_midi_ci::MidiCiError>(())
//! ```

pub mod device;
pub mod encoding;
mod error;
pub mod message;
pub mod profile;
pub mod property;
pub mod subscription;

pub use device::{Device, DeviceListener, DeviceOptions, DiscoveredDevice, Output};
pub use encoding::Encoding;
pub use error::MidiCiError;
pub use message::{
    Acknowledgement, ChannelAddress, ChannelInGroup, DeviceFeatures, DeviceIdentity, DeviceInfo,
    Header, Message, MessageReport, Muid, Parsed, Profile, PropertyCapabilities, PropertyChunk,
    RequestId,
};
