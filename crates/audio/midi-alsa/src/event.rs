// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! MIDI 1.0 messages to and from ALSA sequencer events.
//!
//! Written from the event layout in alsa-lib's public documentation, so that it runs and is
//! tested on every OS. A test on Linux compares the numbers with alsa-lib's own.

use syrp_midi::MidiMessage;

use crate::AlsaMidiError;

/// Sequencer event types.
pub(crate) mod kind {
    pub(crate) const NOTE_ON: u8 = 6;
    pub(crate) const NOTE_OFF: u8 = 7;
    pub(crate) const KEY_PRESSURE: u8 = 8;
    pub(crate) const CONTROLLER: u8 = 10;
    pub(crate) const PROGRAM_CHANGE: u8 = 11;
    pub(crate) const CHANNEL_PRESSURE: u8 = 12;
    pub(crate) const PITCH_BEND: u8 = 13;
    pub(crate) const CONTROL_14: u8 = 14;
    pub(crate) const NRPN: u8 = 15;
    pub(crate) const RPN: u8 = 16;
    pub(crate) const SONG_POSITION: u8 = 20;
    pub(crate) const SONG_SELECT: u8 = 21;
    pub(crate) const QUARTER_FRAME: u8 = 22;
    pub(crate) const START: u8 = 30;
    pub(crate) const CONTINUE: u8 = 31;
    pub(crate) const STOP: u8 = 32;
    pub(crate) const CLOCK: u8 = 36;
    pub(crate) const TUNE_REQUEST: u8 = 40;
    pub(crate) const RESET: u8 = 41;
    pub(crate) const SENSING: u8 = 42;
    pub(crate) const CLIENT_START: u8 = 60;
    pub(crate) const CLIENT_EXIT: u8 = 61;
    pub(crate) const CLIENT_CHANGE: u8 = 62;
    pub(crate) const PORT_START: u8 = 63;
    pub(crate) const PORT_EXIT: u8 = 64;
    pub(crate) const PORT_CHANGE: u8 = 65;
    pub(crate) const SYSEX: u8 = 130;
}

/// The longest incoming SysEx, framing included, that is assembled (16 MiB, Syrp's choice): it
/// stops a sender that never ends its SysEx from using up memory.
pub(crate) const MAX_SYSEX_BYTES: usize = 16 * 1024 * 1024;

/// The most bytes of a SysEx put in one event. Small events fit any receiver's event pool.
pub(crate) const SYSEX_CHUNK: usize = 256;

/// How many senders may have an unfinished SysEx on one port at a time.
const MAX_PENDING: usize = 32;

/// A sequencer address: a client number and one of its ports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Addr {
    pub(crate) client: u8,
    pub(crate) port: u8,
}

/// A sequencer event without its queueing fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SeqEvent<B> {
    pub(crate) kind: u8,
    /// The 12 data bytes of a fixed-length event, in memory order.
    pub(crate) data: [u8; 12],
    /// The bytes of a variable-length event.
    pub(crate) ext: B,
}

/// A received event with where it came from and the local port it arrived at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Received {
    pub(crate) source: Addr,
    pub(crate) port: u8,
    pub(crate) event: SeqEvent<Vec<u8>>,
}

/// The data of a controller-like event: channel, three unused bytes, parameter, value.
fn control(channel: u8, param: u32, value: i32) -> [u8; 12] {
    let mut data = [0; 12];
    data[0] = channel;
    data[4..8].copy_from_slice(&param.to_ne_bytes());
    data[8..12].copy_from_slice(&value.to_ne_bytes());
    data
}

/// Turns one message into sequencer events, calling `emit` for each in order. A SysEx longer
/// than [`SYSEX_CHUNK`] becomes several events.
///
/// Fails with `NotSendable`, before anything is emitted, for Standard MIDI File meta events and
/// undefined status bytes, or with the first error of `emit`.
pub(crate) fn encode<'a>(
    message: &'a [u8],
    mut emit: impl FnMut(SeqEvent<&'a [u8]>) -> Result<(), AlsaMidiError>,
) -> Result<(), AlsaMidiError> {
    let fixed = |kind, data| SeqEvent {
        kind,
        data,
        ext: &[][..],
    };
    let event = match *message {
        [0xF0, ..] => {
            return message.chunks(SYSEX_CHUNK).try_for_each(|chunk| {
                emit(SeqEvent {
                    kind: kind::SYSEX,
                    data: [0; 12],
                    ext: chunk,
                })
            });
        }
        [status @ 0x80..=0xAF, note, value] => {
            let kind = match status >> 4 {
                0x8 => kind::NOTE_OFF,
                0x9 => kind::NOTE_ON,
                _ => kind::KEY_PRESSURE,
            };
            let mut data = [0; 12];
            data[..3].copy_from_slice(&[status & 0xF, note, value]);
            fixed(kind, data)
        }
        [s @ 0xB0..=0xBF, number, value] => fixed(
            kind::CONTROLLER,
            control(s & 0xF, number.into(), value.into()),
        ),
        [s @ 0xC0..=0xCF, v] => fixed(kind::PROGRAM_CHANGE, control(s & 0xF, 0, v.into())),
        [s @ 0xD0..=0xDF, v] => fixed(kind::CHANNEL_PRESSURE, control(s & 0xF, 0, v.into())),
        // The sequencer's pitch bend is signed, with 0 in the centre.
        [s @ 0xE0..=0xEF, lsb, msb] => fixed(
            kind::PITCH_BEND,
            control(s & 0xF, 0, join14(msb, lsb) - 8192),
        ),
        [0xF1, v] => fixed(kind::QUARTER_FRAME, control(0, 0, v.into())),
        [0xF2, lsb, msb] => fixed(kind::SONG_POSITION, control(0, 0, join14(msb, lsb))),
        [0xF3, v] => fixed(kind::SONG_SELECT, control(0, 0, v.into())),
        [status] => {
            let (_, kind) = SINGLE_BYTE
                .iter()
                .find(|(s, _)| *s == status)
                .ok_or(AlsaMidiError::NotSendable)?;
            fixed(*kind, [0; 12])
        }
        _ => return Err(AlsaMidiError::NotSendable),
    };
    emit(event)
}

/// Messages that are only a status byte, with their event types.
const SINGLE_BYTE: [(u8, u8); 7] = [
    (0xF6, kind::TUNE_REQUEST),
    (0xF8, kind::CLOCK),
    (0xFA, kind::START),
    (0xFB, kind::CONTINUE),
    (0xFC, kind::STOP),
    (0xFE, kind::SENSING),
    (0xFF, kind::RESET),
];

fn join14(msb: u8, lsb: u8) -> i32 {
    (i32::from(msb) << 7) | i32::from(lsb)
}

fn malformed<T>(_: T) -> AlsaMidiError {
    AlsaMidiError::MalformedEvent
}

/// `value` as a 7-bit number.
fn seven(value: impl TryInto<u8>) -> Result<u8, AlsaMidiError> {
    match value.try_into() {
        Ok(v) if v < 0x80 => Ok(v),
        _ => Err(AlsaMidiError::MalformedEvent),
    }
}

/// `value` as a 14-bit number: its high and low seven bits.
fn split14(value: u32) -> Result<[u8; 2], AlsaMidiError> {
    Ok([seven(value >> 7)?, (value & 0x7F) as u8])
}

/// Rebuilds MIDI 1.0 messages from the events arriving at one port.
///
/// A SysEx may span any number of events; it is assembled per sender and delivered whole with
/// the time of its last event, so delivered timestamps never run backwards. Real-time messages
/// may arrive inside one; any other message ends it unfinished.
#[derive(Debug, Default)]
pub(crate) struct Decoder {
    /// The unfinished SysEx of each sender, `0xF0` included.
    pending: Vec<(Addr, Vec<u8>)>,
}

impl Decoder {
    /// Forgets every unfinished SysEx.
    pub(crate) fn reset(&mut self) {
        self.pending.clear();
    }

    /// Decodes one event, calling `emit` with each message in it, stamped `timestamp`. Events
    /// that carry no MIDI 1.0 message are ignored. After an error the decoder carries on with
    /// the next event.
    pub(crate) fn feed(
        &mut self,
        source: Addr,
        event: &SeqEvent<Vec<u8>>,
        timestamp: f64,
        mut emit: impl FnMut(&MidiMessage),
    ) -> Result<(), AlsaMidiError> {
        let mut deliver = |bytes: &[u8]| {
            let message = MidiMessage::from_bytes(bytes).map_err(malformed)?;
            emit(&message.with_timestamp(timestamp));
            Ok(())
        };
        if event.kind == kind::SYSEX {
            return self.sysex(source, &event.ext, deliver);
        }
        let d = &event.data;
        let param = u32::from_ne_bytes([d[4], d[5], d[6], d[7]]);
        let signed = i32::from_ne_bytes([d[8], d[9], d[10], d[11]]);
        // Negative values become huge, so the range checks reject them.
        let value = signed.cast_unsigned();
        if let Some((status, _)) = SINGLE_BYTE.iter().find(|(_, k)| *k == event.kind) {
            let result = match status {
                0xF8.. => Ok(()),
                _ => self.interrupt(source),
            };
            return deliver(&[*status]).and(result);
        }
        let status = |high: u8| match d[0] {
            channel @ 0..=0xF => Ok(high | channel),
            _ => Err(AlsaMidiError::MalformedEvent),
        };
        let mut controllers = |pairs: &[(u8, u8)]| {
            let status = status(0xB0)?;
            pairs
                .iter()
                .try_for_each(|(n, v)| deliver(&[status, *n, *v]))
        };
        match event.kind {
            kind::NOTE_OFF => deliver(&[status(0x80)?, d[1], d[2]]),
            kind::NOTE_ON => deliver(&[status(0x90)?, d[1], d[2]]),
            kind::KEY_PRESSURE => deliver(&[status(0xA0)?, d[1], d[2]]),
            kind::CONTROLLER => controllers(&[(seven(param)?, seven(value)?)]),
            kind::PROGRAM_CHANGE => deliver(&[status(0xC0)?, seven(value)?]),
            kind::CHANNEL_PRESSURE => deliver(&[status(0xD0)?, seven(value)?]),
            kind::PITCH_BEND => {
                let [msb, lsb] = split14(signed.saturating_add(8192).cast_unsigned())?;
                deliver(&[status(0xE0)?, lsb, msb])
            }
            kind::CONTROL_14 => {
                let (number, [msb, lsb]) = (seven(param)?, split14(value)?);
                // Controllers 0 to 31 have their low halves at 32 to 63; others have none.
                match number {
                    0..32 => controllers(&[(number, msb), (number + 32, lsb)]),
                    _ => controllers(&[(number, seven(value)?)]),
                }
            }
            kind::NRPN | kind::RPN => {
                let ([number_msb, number_lsb], [msb, lsb]) = (split14(param)?, split14(value)?);
                let select = if event.kind == kind::RPN { 100 } else { 98 };
                controllers(&[
                    (select + 1, number_msb),
                    (select, number_lsb),
                    (6, msb),
                    (38, lsb),
                ])
            }
            kind::QUARTER_FRAME => deliver(&[0xF1, seven(value)?]),
            kind::SONG_POSITION => {
                let [msb, lsb] = split14(value)?;
                deliver(&[0xF2, lsb, msb])
            }
            kind::SONG_SELECT => deliver(&[0xF3, seven(value)?]),
            _ => return Ok(()),
        }
        .and(self.interrupt(source))
    }

    /// Drops the sender's unfinished SysEx, which another message has ended.
    fn interrupt(&mut self, source: Addr) -> Result<(), AlsaMidiError> {
        match self.take(source) {
            Some(_) => Err(AlsaMidiError::SysExSequence),
            None => Ok(()),
        }
    }

    fn take(&mut self, source: Addr) -> Option<Vec<u8>> {
        let at = self.pending.iter().position(|(from, _)| *from == source)?;
        Some(self.pending.remove(at).1)
    }

    fn sysex(
        &mut self,
        source: Addr,
        chunk: &[u8],
        mut deliver: impl FnMut(&[u8]) -> Result<(), AlsaMidiError>,
    ) -> Result<(), AlsaMidiError> {
        let (Some(first), Some(last)) = (chunk.first(), chunk.last()) else {
            return Ok(());
        };
        let (starts, ends) = (*first == 0xF0, *last == 0xF7);
        let pending = self.take(source);
        let data = &chunk[usize::from(starts)..chunk.len() - usize::from(ends)];
        if data.iter().any(|b| *b >= 0x80) {
            return Err(AlsaMidiError::MalformedEvent);
        }
        let (mut bytes, result) = match (starts, pending) {
            (false, None) => return Err(AlsaMidiError::SysExSequence),
            (false, Some(bytes)) => (bytes, Ok(())),
            (true, None) => (Vec::new(), Ok(())),
            (true, Some(_)) => (Vec::new(), Err(AlsaMidiError::SysExSequence)),
        };
        if bytes.len() + chunk.len() > MAX_SYSEX_BYTES || bytes.try_reserve(chunk.len()).is_err() {
            return Err(AlsaMidiError::SysExTooLong);
        }
        bytes.extend_from_slice(chunk);
        if ends {
            return result.and(deliver(&bytes));
        }
        if self.pending.len() == MAX_PENDING {
            self.pending.remove(0);
        }
        self.pending.push((source, bytes));
        result
    }
}
