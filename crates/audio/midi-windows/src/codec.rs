// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WinMM's message formats: packed short messages, split SysEx and millisecond timestamps.

use std::time::Duration;

use syrp_midi::MidiMessage;

/// The largest SysEx an input reassembles; a longer one is dropped whole (Syrp's choice).
pub(crate) const MAX_SYSEX_BYTES: usize = 16 << 20;

/// The length of the short message a status byte starts, or `None` for data bytes, SysEx
/// bytes and the statuses MIDI 1.0 leaves undefined.
fn short_len(status: u8) -> Option<usize> {
    match status {
        0x80..=0xBF | 0xE0..=0xEF | 0xF2 => Some(3),
        0xC0..=0xDF | 0xF1 | 0xF3 => Some(2),
        0xF6 | 0xF8 | 0xFA..=0xFC | 0xFE | 0xFF => Some(1),
        _ => None,
    }
}

/// Packs a message of up to three bytes with its status in the low byte, as
/// `midiOutShortMsg` takes it. `None` if `bytes` is not one whole short message.
pub(crate) fn pack_short(bytes: &[u8]) -> Option<u32> {
    if short_len(*bytes.first()?)? != bytes.len() {
        return None;
    }
    let mut word = [0; 4];
    word[..bytes.len()].copy_from_slice(bytes);
    Some(u32::from_le_bytes(word))
}

/// The message in a `MIM_DATA` word. WinMM expands running status, so a word without a status
/// byte is malformed; it gives `None`, as do data bytes above 127. Unused bytes are ignored.
pub(crate) fn unpack_short(word: u32) -> Option<MidiMessage> {
    let bytes = word.to_le_bytes();
    MidiMessage::from_bytes(&bytes[..short_len(bytes[0])?]).ok()
}

/// Seconds since `midiInStart` for a `DWORD` millisecond timestamp, which wraps every 49.7
/// days. `elapsed` is the time since the start on the performance counter; the result is the
/// one unwrapped value nearest to it, so silence of any length is handled.
pub(crate) fn unwrap_millis(millis: u32, elapsed: f64) -> f64 {
    const WRAP: f64 = 4_294_967_296.0;
    let millis = f64::from(millis);
    let wraps = ((elapsed * 1000.0 - millis) / WRAP).round().max(0.0);
    (wraps * WRAP + millis) / 1000.0
}

/// How long to wait for a driver to send `len` bytes of SysEx: about three times what a DIN
/// cable needs (3,125 bytes a second), plus a second.
pub(crate) fn sysex_timeout(len: usize) -> Duration {
    Duration::from_millis(1000_u64.saturating_add(len as u64))
}

/// Joins SysEx that arrives split across driver buffers.
#[derive(Debug, Default)]
pub(crate) struct SysExAssembler {
    bytes: Vec<u8>,
    seconds: f64,
}

impl SysExAssembler {
    /// Forgets an unfinished SysEx; the rest of it will be ignored.
    pub(crate) fn abort(&mut self) {
        self.bytes.clear();
    }

    /// Adds one buffer's bytes, received at `seconds`, calling `emit` for each SysEx they
    /// complete. The message's timestamp is that of the buffer holding its `F0`.
    pub(crate) fn feed(
        &mut self,
        fragment: &[u8],
        seconds: f64,
        mut emit: impl FnMut(MidiMessage),
    ) {
        for &b in fragment {
            match b {
                0xF0 => {
                    self.bytes.clear();
                    self.seconds = seconds;
                    self.push(b);
                }
                _ if self.bytes.is_empty() => {} // the tail of a SysEx that was dropped
                0..=0x7F => self.push(b),
                0xF7 => {
                    self.push(b);
                    if let Ok(m) = MidiMessage::from_bytes(&self.bytes) {
                        emit(m.with_timestamp(self.seconds));
                    }
                    self.bytes.clear();
                }
                0xF8.. => {} // real-time bytes arrive as short messages
                _ => self.abort(),
            }
        }
    }

    fn push(&mut self, b: u8) {
        if self.bytes.len() < MAX_SYSEX_BYTES && self.bytes.try_reserve(1).is_ok() {
            self.bytes.push(b);
        } else {
            self.bytes = Vec::new();
        }
    }
}
