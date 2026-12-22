// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The parts of MIDI-CI messages: the [`Header`] and the addresses in it.

mod address;

pub use address::{ChannelAddress, ChannelInGroup, Header, Muid};
