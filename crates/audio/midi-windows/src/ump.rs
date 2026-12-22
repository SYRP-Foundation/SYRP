// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Conversion between MIDI 1.0 messages and the Universal MIDI Packets that Windows MIDI
//! Services carries, using the codecs of `syrp-midi`.

use syrp_midi::{BytesToUmp, MidiData, MidiMessage, MidiMessageKind, UmpMessageType, UmpPacket};

use crate::WindowsMidiError;
use crate::codec::SysExAssembler;

/// Calls `emit` with the packets of `message` on `group` (0 to 15), in order.
pub(crate) fn message_to_packets(
    message: &MidiMessage,
    group: u8,
    emit: impl FnMut(UmpPacket),
) -> Result<(), WindowsMidiError> {
    if message.kind() == MidiMessageKind::Meta {
        return Err(WindowsMidiError::NotSendable);
    }
    let mut encoder = BytesToUmp::new(group).ok_or(WindowsMidiError::PortNotFound)?;
    encoder.feed(message.bytes(), emit);
    Ok(())
}

/// Splits whole packets into runs of at most `max` words, never inside a packet. A packet
/// longer than `max` gets a run of its own.
pub(crate) fn split_packets(mut words: &[u32], max: usize) -> impl Iterator<Item = &[u32]> {
    std::iter::from_fn(move || {
        let mut len = 0;
        while let Some(&first) = words.get(len) {
            #[allow(clippy::cast_possible_truncation)] // four bits
            let packet = UmpMessageType::from_nibble((first >> 28) as u8).word_count();
            if len > 0 && len + packet > max {
                break;
            }
            len = (len + packet).min(words.len());
        }
        let run = words.split_off(..len)?;
        (!run.is_empty()).then_some(run)
    })
}

/// Rebuilds the MIDI 1.0 messages of one group from an endpoint's packets.
#[derive(Debug)]
pub(crate) struct GroupReceiver {
    group: u8,
    sysex: SysExAssembler,
}

impl GroupReceiver {
    pub(crate) fn new(group: u8) -> Self {
        GroupReceiver {
            group,
            sysex: SysExAssembler::default(),
        }
    }

    /// Forgets an unfinished SysEx.
    pub(crate) fn reset(&mut self) {
        self.sysex.abort();
    }

    /// Reads the packets in `words`, received at `seconds`, calling `emit` for each message
    /// they complete. Packets for other groups or with no MIDI 1.0 form are skipped, and words
    /// after a malformed packet are ignored, as its length cannot be trusted.
    pub(crate) fn feed(
        &mut self,
        mut words: &[u32],
        seconds: f64,
        mut emit: impl FnMut(MidiMessage),
    ) {
        while !words.is_empty() {
            let Ok((packet, rest)) = UmpPacket::read(words) else {
                self.sysex.abort();
                return;
            };
            words = rest;
            if packet.group() == Some(self.group) {
                self.packet(packet, seconds, &mut emit);
            }
        }
    }

    fn packet(&mut self, packet: UmpPacket, seconds: f64, emit: &mut impl FnMut(MidiMessage)) {
        let is_sysex = packet.message_type() == UmpMessageType::Data64;
        let Some(source) = packet.midi1_bytes() else {
            return;
        };
        let mut bytes = [0; 8];
        let len = source.len();
        for (to, from) in bytes.iter_mut().zip(source) {
            *to = from;
        }
        let bytes = &bytes[..len];
        if is_sysex {
            self.sysex.feed(bytes, seconds, emit);
        } else if let Ok(message) = MidiMessage::from_bytes(bytes) {
            if bytes[0] < 0xF8 {
                self.sysex.abort(); // any status but real-time ends a SysEx
            }
            emit(message.with_timestamp(seconds));
        }
    }
}
