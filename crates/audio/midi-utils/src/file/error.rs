// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`MidiFileError`] and its `SYRP-MIDIFILE` codes.

use std::fmt;
use std::io;

use syrp_error::{Diagnostic, ErrorCode};

use crate::sequence::SequenceError;

/// Errors from reading, writing and configuring a [`MidiFile`](super::MidiFile).
/// ```
/// use syrp_error::Diagnostic;
/// use syrp_midi_utils::file::{MidiFile, ReadLimits};
/// let err = MidiFile::read_from(&mut &b"RIFF"[..], true, ReadLimits::default()).unwrap_err();
/// assert_eq!(err.code().as_str(), "SYRP-MIDIFILE-0001");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MidiFileError {
    /// The input does not start with a usable `MThd` chunk (`SYRP-MIDIFILE-0001`).
    NotAMidiFile,
    /// The header's file type is above 2, or a type 0 file declares more than one track
    /// (`SYRP-MIDIFILE-0002`).
    UnsupportedType,
    /// The time format is not one the header allows (`SYRP-MIDIFILE-0003`).
    InvalidTimeFormat,
    /// The input ended before every declared chunk was read (`SYRP-MIDIFILE-0004`).
    Truncated,
    /// A track holds an event that is not valid (`SYRP-MIDIFILE-0005`).
    #[non_exhaustive]
    MalformedTrack {
        /// The track, counted from 0.
        track: usize,
        /// Where the event starts, in bytes from the start of the track chunk's data.
        offset: usize,
    },
    /// The input exceeds the caller's [`ReadLimits`](super::ReadLimits)
    /// (`SYRP-MIDIFILE-0006`).
    LimitExceeded,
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
            MidiFileError::NotAMidiFile => "not a Standard MIDI File",
            MidiFileError::UnsupportedType => "unsupported Standard MIDI File type",
            MidiFileError::InvalidTimeFormat => "invalid MIDI file time format",
            MidiFileError::Truncated => "the MIDI file ends too early",
            MidiFileError::MalformedTrack { track, offset } => {
                return write!(f, "malformed event in MIDI track {track} at byte {offset}");
            }
            MidiFileError::LimitExceeded => "the MIDI file exceeds the read limits",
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
            MidiFileError::NotAMidiFile => "SYRP-MIDIFILE-0001",
            MidiFileError::UnsupportedType => "SYRP-MIDIFILE-0002",
            MidiFileError::InvalidTimeFormat => "SYRP-MIDIFILE-0003",
            MidiFileError::Truncated => "SYRP-MIDIFILE-0004",
            MidiFileError::MalformedTrack { .. } => "SYRP-MIDIFILE-0005",
            MidiFileError::LimitExceeded => "SYRP-MIDIFILE-0006",
            MidiFileError::TooManyTracks => "SYRP-MIDIFILE-0007",
            MidiFileError::TimestampOutOfRange => "SYRP-MIDIFILE-0008",
            MidiFileError::TooLong => "SYRP-MIDIFILE-0009",
            MidiFileError::OutOfMemory => "SYRP-MIDIFILE-0010",
            MidiFileError::Io(_) => "SYRP-MIDIFILE-0011",
        })
    }
}

/// Only ever called for insertions, whose one failure is running out of memory.
impl From<SequenceError> for MidiFileError {
    fn from(_: SequenceError) -> Self {
        MidiFileError::OutOfMemory
    }
}
