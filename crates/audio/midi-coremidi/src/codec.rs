// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! MIDI 1.0 messages to and from the Universal MIDI Packets in CoreMIDI event lists.

use syrp_midi::{
    BytesToUmp, MidiData, MidiMessage, MidiMessageKind, SysExStatus, UmpMessageType, UmpPacket,
};

use crate::CoreMidiError;

/// The longest incoming SysEx, framing included, that [`UmpDecoder`] assembles (16 MiB).
/// The limit is Syrp's choice: it stops a sender that never ends its SysEx from using up memory.
/// ```
/// assert_eq!(syrp_midi_coremidi::MAX_SYSEX_BYTES, 16 * 1024 * 1024);
/// ```
pub const MAX_SYSEX_BYTES: usize = 16 * 1024 * 1024;

/// SysEx buffers larger than this are given back once their message is complete.
const KEPT_BYTES: usize = 64 * 1024;

/// Calls `f` with each packet in `words`, or with `None` where one is malformed or cut short.
/// Reads to the end whatever `f` returns, and gives back its first error.
pub(crate) fn read_packets(
    mut words: &[u32],
    mut f: impl FnMut(Option<UmpPacket>) -> Result<(), CoreMidiError>,
) -> Result<(), CoreMidiError> {
    let mut result = Ok(());
    while let Some(first) = words.first() {
        let size = UmpMessageType::from_nibble((first >> 28) as u8).word_count();
        let packet = UmpPacket::read(words).ok().map(|(packet, _)| packet);
        words = words.get(size..).unwrap_or_default();
        result = result.and(f(packet));
    }
    result
}

/// Rebuilds MIDI 1.0 messages from the words of CoreMIDI event packets.
///
/// Feed it the words of each packet as they arrive. A SysEx may span any number of packets and
/// lists: it is assembled per group and delivered whole, with the time of its last packet, so
/// delivered timestamps never run backwards. Other messages of the group are delivered as they
/// come, even inside a SysEx. Packets with no MIDI 1.0 form (utility, MIDI 2.0 channel voice,
/// SysEx8, flex data, stream) are skipped, and the group number is not reported.
/// ```
/// use syrp_midi::{MidiData, UmpPacket};
/// let note = UmpPacket::midi1_channel_voice(0, 0x90, 60, 100)?;
/// let mut decoder = syrp_midi_coremidi::UmpDecoder::new();
/// decoder.feed(note.words(), 1.5, |m| {
///     assert_eq!((m.bytes(), m.timestamp()), (&[0x90, 60, 100][..], 1.5));
/// })?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Default)]
pub struct UmpDecoder {
    /// The unfinished SysEx of each group, `0xF0` included; empty when there is none.
    sysex: [Vec<u8>; 16],
}

impl UmpDecoder {
    /// A decoder with no SysEx in progress.
    /// ```
    /// let _decoder = syrp_midi_coremidi::UmpDecoder::new();
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets every unfinished SysEx (after the input was stopped, say).
    /// ```
    /// use syrp_midi::{SysExStatus, UmpPacket};
    /// let start = UmpPacket::sysex7(0, SysExStatus::Start, &[1])?;
    /// let end = UmpPacket::sysex7(0, SysExStatus::End, &[2])?;
    /// let mut decoder = syrp_midi_coremidi::UmpDecoder::new();
    /// decoder.feed(start.words(), 0.0, |_| {})?;
    /// decoder.reset();
    /// assert!(decoder.feed(end.words(), 0.0, |_| {}).is_err());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn reset(&mut self) {
        self.sysex.iter_mut().for_each(Vec::clear);
    }

    /// Decodes `words`, calling `emit` with each complete message, stamped `timestamp`.
    ///
    /// # Errors
    /// Bad input never stops the decoder: it skips what it cannot use, decodes the rest, and
    /// returns the first problem.
    /// - [`CoreMidiError::MalformedUmp`]: a packet is cut short or has fields its message type
    ///   does not allow. Unfinished SysEx is dropped, since part of it may be missing.
    /// - [`CoreMidiError::SysExSequence`]: a SysEx continued without a start, or a new one
    ///   started before the last had ended. The incomplete one is dropped.
    /// - [`CoreMidiError::SysExTooLong`]: a SysEx passed [`MAX_SYSEX_BYTES`] or memory ran
    ///   out. It is dropped.
    /// ```
    /// use syrp_midi_coremidi::{CoreMidiError, UmpDecoder};
    /// // A SysEx packet has two words; this one is cut short.
    /// let result = UmpDecoder::new().feed(&[0x3001_0100], 0.0, |_| {});
    /// assert_eq!(result, Err(CoreMidiError::MalformedUmp));
    /// ```
    pub fn feed(
        &mut self,
        words: &[u32],
        timestamp: f64,
        mut emit: impl FnMut(&MidiMessage),
    ) -> Result<(), CoreMidiError> {
        read_packets(words, |packet| match packet {
            Some(packet) => self.packet(packet, timestamp, &mut emit),
            None => {
                self.reset();
                Err(CoreMidiError::MalformedUmp)
            }
        })
    }

    fn packet(
        &mut self,
        packet: UmpPacket,
        timestamp: f64,
        emit: &mut impl FnMut(&MidiMessage),
    ) -> Result<(), CoreMidiError> {
        let Some(bytes) = packet.midi1_bytes() else {
            return Ok(());
        };
        let mut deliver = |bytes: &[u8]| {
            let message =
                MidiMessage::from_bytes(bytes).map_err(|_| CoreMidiError::MalformedUmp)?;
            emit(&message.with_timestamp(timestamp));
            Ok(())
        };
        let (Some(status), Some(group)) = (packet.sysex_status(), packet.group()) else {
            let mut short = [0; 8];
            let len = bytes.len();
            short.iter_mut().zip(bytes).for_each(|(to, b)| *to = b);
            return deliver(&short[..len]);
        };
        let buffer = &mut self.sysex[usize::from(group & 0xF)];
        let starts = matches!(status, SysExStatus::Complete | SysExStatus::Start);
        let ends = matches!(status, SysExStatus::Complete | SysExStatus::End);
        if !starts && buffer.is_empty() {
            return Err(CoreMidiError::SysExSequence);
        }
        let mut result = Ok(());
        if starts && !buffer.is_empty() {
            buffer.clear();
            result = Err(CoreMidiError::SysExSequence);
        }
        if buffer.len() + bytes.len() > MAX_SYSEX_BYTES || buffer.try_reserve(bytes.len()).is_err()
        {
            *buffer = Vec::new();
            return Err(CoreMidiError::SysExTooLong);
        }
        buffer.extend(bytes);
        if ends {
            result = result.and(deliver(buffer));
            buffer.clear();
            buffer.shrink_to(KEPT_BYTES);
        }
        result
    }
}

/// Converts one message to Universal MIDI Packets on group 0, calling `emit` for each in order.
/// A long SysEx becomes as many packets as it needs.
///
/// # Errors
/// [`CoreMidiError::NotSendable`], before anything is emitted, for Standard MIDI File meta
/// events and undefined status bytes, which mean nothing to a device.
/// ```
/// use syrp_midi::MidiMessage;
/// use syrp_midi_coremidi::{CoreMidiError, encode_message};
/// let mut words = Vec::new();
/// encode_message(&MidiMessage::note_on(1, 60, 100)?, |p| words.extend_from_slice(p.words()))?;
/// assert_eq!(words, [0x2090_3C64]);
/// let tempo = MidiMessage::meta(0x51, &[7, 0xA1, 0x20])?;
/// assert_eq!(encode_message(&tempo, |_| {}), Err(CoreMidiError::NotSendable));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn encode_message(
    message: &MidiMessage,
    mut emit: impl FnMut(UmpPacket),
) -> Result<(), CoreMidiError> {
    if message.kind() == MidiMessageKind::Meta {
        return Err(CoreMidiError::NotSendable);
    }
    let mut encoder = BytesToUmp::new(0).ok_or(CoreMidiError::NotSendable)?;
    let mut emitted = false;
    encoder.feed(message.bytes(), |packet| {
        emitted = true;
        emit(packet);
    });
    if emitted {
        Ok(())
    } else {
        Err(CoreMidiError::NotSendable)
    }
}
