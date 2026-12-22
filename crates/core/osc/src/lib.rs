// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Open Sound Control 1.0: addresses and patterns, arguments, messages, bundles, the wire
//! format, and sending and receiving over UDP.
//!
//! ```
//! use syrp_osc::{OscMessage, OscPacket};
//! let mut message = OscMessage::parse("/mixer/1/gain")?;
//! message.add_float32(0.5);
//! let bytes = OscPacket::from(message.clone()).encode()?;
//! assert_eq!(OscPacket::decode(&bytes)?, OscPacket::Message(message));
//! # Ok::<(), syrp_osc::OscError>(())
//! ```
#![forbid(unsafe_code)]

mod address;
mod codec;
mod error;
mod packet;
mod receiver;
mod sender;
mod types;

pub use address::{OscAddress, OscAddressPattern};
pub use codec::MAX_BUNDLE_DEPTH;
pub use error::OscError;
pub use packet::{OscBundle, OscMessage, OscPacket};
pub use receiver::{ListenerId, OscListeners, OscReceiver};
pub use sender::{MAX_PACKET_SIZE, OscSender};
pub use syrp_error::Diagnostic;
pub use types::{OscArgument, OscColour, OscTimeTag, OscType};
