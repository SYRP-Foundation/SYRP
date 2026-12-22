// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The Standard MIDI File writer.

use std::io::Write;

use syrp_midi::{MidiData, MidiMessageKind};

use super::{MidiFile, MidiFileError, SmfType};
use crate::message::is_end_of_track;
use crate::sequence::{MidiEventHolder, MidiMessageSequence};

/// The largest value a variable-length quantity can hold.
const MAX_VLQ: u32 = 0x0FFF_FFFF;
/// Whole numbers up to this one are exact in an `f64`.
const MAX_TICKS: f64 = 9_007_199_254_740_992.0;

impl MidiFile {
    /// Writes the file as a Standard MIDI File of type `smf_type`.
    ///
    /// Channel messages use running status, and every track ends with one end-of-track event
    /// at its latest event time. Timestamps are taken as ticks and rounded to whole ticks.
    /// Nothing is written when the tracks cannot be stored: a type 0 file holds at most one
    /// track ([`MidiFileError::TooManyTracks`]), and times must be finite, not negative and
    /// at most 268,435,455 ticks apart ([`MidiFileError::TimestampOutOfRange`]).
    /// ```
    /// use syrp_midi_utils::file::{MidiFile, SmfType};
    /// use syrp_midi_utils::sequence::MidiMessageSequence;
    /// let mut file = MidiFile::new();
    /// file.add_track(&MidiMessageSequence::new());
    /// let mut out = Vec::new();
    /// file.write_to(&mut out, SmfType::Multi)?;
    /// assert_eq!(out[14..], *b"MTrk\x00\x00\x00\x04\x00\xFF\x2F\x00");
    /// # Ok::<(), syrp_midi_utils::file::MidiFileError>(())
    /// ```
    #[doc(alias = "writeTo")]
    pub fn write_to(&self, out: &mut dyn Write, smf_type: SmfType) -> Result<(), MidiFileError> {
        let count = u16::try_from(self.num_tracks()).map_err(|_| MidiFileError::TooManyTracks)?;
        if smf_type == SmfType::Single && count > 1 {
            return Err(MidiFileError::TooManyTracks);
        }
        let mut bytes = Vec::new();
        append(&mut bytes, b"MThd\x00\x00\x00\x06")?;
        append(&mut bytes, &smf_type.number().to_be_bytes())?;
        append(&mut bytes, &count.to_be_bytes())?;
        append(&mut bytes, &self.time_format.header_code().to_be_bytes())?;
        for track in &self.tracks {
            write_track(&mut bytes, track)?;
        }
        out.write_all(&bytes)
            .map_err(|e| MidiFileError::Io(e.kind()))
    }
}

/// Appends `data`, reporting a failed allocation.
fn append(out: &mut Vec<u8>, data: &[u8]) -> Result<(), MidiFileError> {
    out.try_reserve(data.len())
        .map_err(|_| MidiFileError::OutOfMemory)?;
    out.extend_from_slice(data);
    Ok(())
}

/// Appends `value` as a variable-length quantity in its shortest form.
fn append_vlq(out: &mut Vec<u8>, value: u32) -> Result<(), MidiFileError> {
    if value > MAX_VLQ {
        return Err(MidiFileError::TooLong);
    }
    let group = |i: u32| ((value >> (7 * i)) & 0x7F) as u8;
    let bytes = [group(3) | 0x80, group(2) | 0x80, group(1) | 0x80, group(0)];
    let skip = bytes[..3].iter().take_while(|b| **b == 0x80).count();
    append(out, &bytes[skip..])
}

/// Appends the length of `data` and then `data` itself.
fn append_sized(out: &mut Vec<u8>, data: &[u8]) -> Result<(), MidiFileError> {
    let len = u32::try_from(data.len()).map_err(|_| MidiFileError::TooLong)?;
    append_vlq(out, len)?;
    append(out, data)
}

/// The whole tick nearest to `time`.
fn to_ticks(time: f64) -> Result<u64, MidiFileError> {
    let ticks = time.round();
    if (0.0..=MAX_TICKS).contains(&ticks) {
        // A whole number in 0..=2^53, so the cast is exact.
        Ok(ticks as u64)
    } else {
        Err(MidiFileError::TimestampOutOfRange)
    }
}

fn write_track(out: &mut Vec<u8>, track: &MidiMessageSequence) -> Result<(), MidiFileError> {
    append(out, b"MTrk\x00\x00\x00\x00")?;
    let start = out.len();
    // Already in order unless the caller moved an event with `message_mut` and did not sort.
    let mut events: Vec<&MidiEventHolder> = Vec::new();
    events
        .try_reserve_exact(track.len())
        .map_err(|_| MidiFileError::OutOfMemory)?;
    events.extend(track);
    events.sort_by(|a, b| a.time().total_cmp(&b.time()));

    let mut now = 0;
    let mut running = None;
    let mut append_delta = |out: &mut Vec<u8>, time: f64| {
        let ticks = to_ticks(time)?;
        // Sorted, so never negative.
        let delta = u32::try_from(ticks - now)
            .ok()
            .filter(|d| *d <= MAX_VLQ)
            .ok_or(MidiFileError::TimestampOutOfRange)?;
        now = ticks;
        append_vlq(out, delta)
    };
    for event in &events {
        let message = event.message();
        if is_end_of_track(message) {
            continue;
        }
        append_delta(out, event.time())?;
        let bytes = message.bytes();
        match (message.kind(), message.meta_type(), message.meta_data()) {
            (MidiMessageKind::Meta, Some(kind), Some(data)) => {
                running = None;
                append(out, &[0xFF, kind])?;
                append_sized(out, data)?;
            }
            (MidiMessageKind::SysEx, ..) => {
                running = None;
                append(out, &bytes[..1])?;
                append_sized(out, &bytes[1..])?;
            }
            _ if bytes[0] >= 0xF0 => {
                running = None;
                append(out, &[0xF7])?;
                append_sized(out, bytes)?;
            }
            _ => {
                let skip = usize::from(running == Some(bytes[0]));
                running = Some(bytes[0]);
                append(out, &bytes[skip..])?;
            }
        }
    }
    append_delta(out, events.last().map_or(0.0, |e| e.time()))?;
    append(out, &[0xFF, 0x2F, 0x00])?;

    let len = u32::try_from(out.len() - start).map_err(|_| MidiFileError::TooLong)?;
    out[start - 4..start].copy_from_slice(&len.to_be_bytes());
    Ok(())
}
