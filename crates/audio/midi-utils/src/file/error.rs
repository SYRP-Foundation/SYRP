// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`MidiFileError`] and its `SYRP-MIDIFILE` codes.

use std::fmt;
use std::io;

use syrp_error::{Diagnostic, ErrorCode};

/// Errors from writing and configuring a [`MidiFile`](super::MidiFile).
/// ```
/// use syrp_error::Diagnostic;
/// let mut file = syrp_midi_utils::file::MidiFile::new();
/// let err = file.set_ticks_per_quarter_note(0).unwrap_err();
/// assert_eq!(err.code().as_str(), "SYRP-MIDIFILE-0003");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MidiFileError {
    /// The time format is not one the header allows (`SYRP-MIDIFILE-0003`).
    InvalidTimeFormat,
    /// More tracks than the file type can hold: 1 for type 0, 65535 otherwise
    /// (`SYRP-MIDIFILE-0007`).
    TooManyTracks,
    /// A timestamp is negative or not finite, or two neighbouring events are more than
    /// 268,435,455 ticks apart (`SYRP-MIDIFILE-0008`).
    TimestampOutOfRange,
    /// An event or a track is too long for the format's length fields
    /// (`SYRP-MIDIFILE-0009`).
    TooLong,
    /// The allocator could not provide the memory needed (`SYRP-MIDIFILE-0010`).
    OutOfMemory,
    /// The underlying stream failed (`SYRP-MIDIFILE-0011`).
    Io(io::ErrorKind),
}

impl fmt::Display for MidiFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            MidiFileError::InvalidTimeFormat => "invalid MIDI file time format",
            MidiFileError::TooManyTracks => "too many tracks for the MIDI file type",
            MidiFileError::TimestampOutOfRange => "timestamp cannot be stored in a MIDI file",
            MidiFileError::TooLong => "event or track too long for a MIDI file",
            MidiFileError::OutOfMemory => "out of memory for a MIDI file",
            MidiFileError::Io(kind) => return write!(f, "MIDI file stream error: {kind}"),
        })
    }
}

impl std::error::Error for MidiFileError {}

impl Diagnostic for MidiFileError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            MidiFileError::InvalidTimeFormat => "SYRP-MIDIFILE-0003",
            MidiFileError::TooManyTracks => "SYRP-MIDIFILE-0007",
            MidiFileError::TimestampOutOfRange => "SYRP-MIDIFILE-0008",
            MidiFileError::TooLong => "SYRP-MIDIFILE-0009",
            MidiFileError::OutOfMemory => "SYRP-MIDIFILE-0010",
            MidiFileError::Io(_) => "SYRP-MIDIFILE-0011",
        })
    }
}
