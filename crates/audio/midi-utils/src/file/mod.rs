// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Standard MIDI Files: [`MidiFile`], in the role of JUCE's `MidiFile`, reads and writes a set
//! of [`MidiMessageSequence`] tracks. The byte layout follows the public Standard MIDI Files
//! 1.0 specification. Message thread only: everything here allocates.
//!
//! Reading keeps every event, including each track's end-of-track event, whose time is the
//! track's length. SysEx packets (`F0` then `F7` events) are joined into one message at the
//! first packet's time; an `F7` escape outside a SysEx becomes the message or messages it
//! carries, and the writer uses that form for system common and real-time messages.
//!
//! ```
//! use syrp_midi::MidiMessage;
//! use syrp_midi_utils::file::{MidiFile, ReadLimits, SmfType};
//! use syrp_midi_utils::sequence::MidiMessageSequence;
//! let mut track = MidiMessageSequence::new();
//! track.add_event(MidiMessage::note_on(1, 60, 100)?, 0.0)?;
//! track.add_event(MidiMessage::note_off(1, 60, 0)?.with_timestamp(96.0), 0.0)?;
//! let mut file = MidiFile::new();
//! file.set_ticks_per_quarter_note(96)?;
//! file.add_track(&track);
//! let mut bytes = Vec::new();
//! file.write_to(&mut bytes, SmfType::Single)?;
//! let (back, kind) = MidiFile::read_from(&mut &bytes[..], true, ReadLimits::default())?;
//! assert_eq!((back.num_tracks(), kind), (1, SmfType::Single));
//! assert_eq!(back.last_timestamp(), Some(96.0));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Open questions
//! JUCE's documentation does not settle these points. Each is Syrp's choice, pinned by a
//! `..._syrp_choice` test, for the parity harness to compare:
//! - A file that ends inside a chunk, or before all the tracks its header declares, is an
//!   error; no partial file is returned.
//! - An event that runs past its chunk's stated length is an error. A track chunk without an
//!   end-of-track event is accepted as it is, and bytes after the end-of-track event are
//!   skipped.
//! - Reading stops after the declared number of tracks; later bytes stay in the stream.
//! - Running status after a SysEx or meta event is an error (the specification says those
//!   events cancel it), as is a SysEx whose last packet lacks its closing `F7` and an escape
//!   that does not hold whole messages.
//! - Note offs created for notes left on have velocity 0 and go at the end of their own
//!   track, before its end-of-track event, by channel and then note.
//! - The writer rounds timestamps to whole ticks and refuses negative ones. It writes exactly
//!   one end-of-track event, at the track's latest event time, whatever the sequence holds.
//! - Without a tempo event a file plays at 120 quarter notes per minute; of several tempo
//!   events at one tick the last (in track order) wins; a tempo of 0 and tempo events
//!   without exactly three data bytes are ignored. 29 frames per second is 30000/1001.
//! - A new file has 480 ticks per quarter note.

mod error;
mod read;
mod times;
mod write;

use crate::sequence::MidiMessageSequence;

pub use error::MidiFileError;
pub use read::ReadLimits;

/// The three Standard MIDI File types.
/// ```
/// use syrp_midi_utils::file::SmfType;
/// assert_eq!(SmfType::Multi.number(), 1);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SmfType {
    /// Type 0: one track holding every channel.
    Single,
    /// Type 1: tracks played together.
    Multi,
    /// Type 2: independent single-track patterns.
    Pattern,
}

impl SmfType {
    /// The number the file header stores: 0, 1 or 2.
    /// ```
    /// assert_eq!(syrp_midi_utils::file::SmfType::Pattern.number(), 2);
    /// ```
    #[must_use]
    pub fn number(self) -> u16 {
        match self {
            SmfType::Single => 0,
            SmfType::Multi => 1,
            SmfType::Pattern => 2,
        }
    }

    fn from_number(number: u16) -> Option<Self> {
        match number {
            0 => Some(SmfType::Single),
            1 => Some(SmfType::Multi),
            2 => Some(SmfType::Pattern),
            _ => None,
        }
    }
}

/// What one tick of a [`MidiFile`] lasts: one of the two forms the file header allows.
/// ```
/// use syrp_midi_utils::file::{MidiFile, TimeFormat};
/// let mut file = MidiFile::new();
/// file.set_smpte_time_format(25, 40)?;
/// let expected = TimeFormat::Smpte { frames_per_second: 25, ticks_per_frame: 40 };
/// assert_eq!(file.time_format(), expected);
/// # Ok::<(), syrp_midi_utils::file::MidiFileError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimeFormat {
    /// Musical time: ticks per quarter note, 1 to 32767.
    TicksPerQuarterNote(u16),
    /// Absolute time.
    Smpte {
        /// 24, 25, 29 (30 drop-frame) or 30.
        frames_per_second: u8,
        /// Ticks per frame, 1 to 255.
        ticks_per_frame: u8,
    },
}

impl TimeFormat {
    /// The header's 16-bit code, as JUCE's `getTimeFormat` documents it: positive for ticks
    /// per quarter note; otherwise the high byte is the negated frame rate and the low byte
    /// the ticks per frame.
    /// ```
    /// use syrp_midi_utils::file::TimeFormat;
    /// let smpte = TimeFormat::Smpte { frames_per_second: 30, ticks_per_frame: 80 };
    /// assert_eq!(smpte.header_code().to_be_bytes(), [0xE2, 0x50]);
    /// ```
    #[must_use]
    pub fn header_code(self) -> i16 {
        match self {
            TimeFormat::TicksPerQuarterNote(ticks) => i16::from_be_bytes(ticks.to_be_bytes()),
            TimeFormat::Smpte {
                frames_per_second,
                ticks_per_frame,
            } => i16::from_be_bytes([frames_per_second.wrapping_neg(), ticks_per_frame]),
        }
    }

    fn from_header_bytes(bytes: [u8; 2]) -> Result<Self, MidiFileError> {
        if bytes[0] < 0x80 {
            Self::musical(u16::from_be_bytes(bytes))
        } else {
            Self::smpte(bytes[0].wrapping_neg(), bytes[1])
        }
    }

    fn musical(ticks: u16) -> Result<Self, MidiFileError> {
        match ticks {
            1..=0x7FFF => Ok(TimeFormat::TicksPerQuarterNote(ticks)),
            _ => Err(MidiFileError::InvalidTimeFormat),
        }
    }

    fn smpte(frames_per_second: u8, ticks_per_frame: u8) -> Result<Self, MidiFileError> {
        match (frames_per_second, ticks_per_frame) {
            (24 | 25 | 29 | 30, 1..) => Ok(TimeFormat::Smpte {
                frames_per_second,
                ticks_per_frame,
            }),
            _ => Err(MidiFileError::InvalidTimeFormat),
        }
    }
}

/// A Standard MIDI File in memory: a time format and a list of tracks, in the role of JUCE's
/// `MidiFile`. Timestamps are in ticks of the [`time_format`](Self::time_format) until
/// [`convert_timestamp_ticks_to_seconds`](Self::convert_timestamp_ticks_to_seconds).
/// ```
/// let file = syrp_midi_utils::file::MidiFile::new();
/// assert_eq!((file.num_tracks(), file.last_timestamp()), (0, None));
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct MidiFile {
    tracks: Vec<MidiMessageSequence>,
    time_format: TimeFormat,
}

impl Default for MidiFile {
    fn default() -> Self {
        Self::new()
    }
}

impl MidiFile {
    /// A file with no tracks and 480 ticks per quarter note (Syrp's choice).
    /// ```
    /// use syrp_midi_utils::file::{MidiFile, TimeFormat};
    /// assert_eq!(MidiFile::new().time_format(), TimeFormat::TicksPerQuarterNote(480));
    /// ```
    #[must_use]
    pub fn new() -> Self {
        MidiFile {
            tracks: Vec::new(),
            time_format: TimeFormat::TicksPerQuarterNote(480),
        }
    }

    /// The number of tracks.
    /// ```
    /// assert_eq!(syrp_midi_utils::file::MidiFile::new().num_tracks(), 0);
    /// ```
    #[doc(alias = "getNumTracks")]
    #[must_use]
    pub fn num_tracks(&self) -> usize {
        self.tracks.len()
    }

    /// The track at `index`, or `None` when there is none.
    /// ```
    /// assert!(syrp_midi_utils::file::MidiFile::new().track(0).is_none());
    /// ```
    #[doc(alias = "getTrack")]
    #[must_use]
    pub fn track(&self, index: usize) -> Option<&MidiMessageSequence> {
        self.tracks.get(index)
    }

    /// Appends a copy of `sequence` as a new track.
    /// ```
    /// use syrp_midi_utils::{MidiMessageSequence, file::MidiFile};
    /// let mut file = MidiFile::new();
    /// file.add_track(&MidiMessageSequence::new());
    /// assert_eq!(file.num_tracks(), 1);
    /// ```
    #[doc(alias = "addTrack")]
    pub fn add_track(&mut self, sequence: &MidiMessageSequence) {
        self.tracks.push(sequence.clone());
    }

    /// Removes every track. The time format is kept.
    /// ```
    /// use syrp_midi_utils::{MidiMessageSequence, file::MidiFile};
    /// let mut file = MidiFile::new();
    /// file.add_track(&MidiMessageSequence::new());
    /// file.clear();
    /// assert_eq!(file.num_tracks(), 0);
    /// ```
    pub fn clear(&mut self) {
        self.tracks.clear();
    }

    /// The time format that gives timestamps their meaning.
    /// ```
    /// use syrp_midi_utils::file::MidiFile;
    /// assert_eq!(MidiFile::new().time_format().header_code(), 480);
    /// ```
    #[doc(alias = "getTimeFormat")]
    #[must_use]
    pub fn time_format(&self) -> TimeFormat {
        self.time_format
    }

    /// Uses musical time with `ticks` (1 to 32767) per quarter note. Existing timestamps are
    /// not rescaled.
    /// ```
    /// use syrp_midi_utils::file::MidiFile;
    /// assert!(MidiFile::new().set_ticks_per_quarter_note(960).is_ok());
    /// assert!(MidiFile::new().set_ticks_per_quarter_note(0).is_err());
    /// ```
    #[doc(alias = "setTicksPerQuarterNote")]
    pub fn set_ticks_per_quarter_note(&mut self, ticks: u16) -> Result<(), MidiFileError> {
        self.time_format = TimeFormat::musical(ticks)?;
        Ok(())
    }

    /// Uses absolute time: `frames_per_second` is 24, 25, 29 or 30 and
    /// `subframe_resolution` the ticks per frame (at least 1). 25 and 40 give millisecond
    /// ticks. Existing timestamps are not rescaled.
    /// ```
    /// use syrp_midi_utils::file::MidiFile;
    /// assert!(MidiFile::new().set_smpte_time_format(25, 40).is_ok());
    /// assert!(MidiFile::new().set_smpte_time_format(60, 40).is_err());
    /// ```
    #[doc(alias = "setSmpteTimeFormat")]
    pub fn set_smpte_time_format(
        &mut self,
        frames_per_second: u8,
        subframe_resolution: u8,
    ) -> Result<(), MidiFileError> {
        self.time_format = TimeFormat::smpte(frames_per_second, subframe_resolution)?;
        Ok(())
    }

    /// The latest timestamp in any track, or `None` when there are no events.
    /// ```
    /// use syrp_midi::MidiMessage;
    /// use syrp_midi_utils::{MidiMessageSequence, file::MidiFile};
    /// let mut track = MidiMessageSequence::new();
    /// track.add_event(MidiMessage::program_change(1, 0)?.with_timestamp(7.0), 0.0)?;
    /// let mut file = MidiFile::new();
    /// file.add_track(&track);
    /// assert_eq!(file.last_timestamp(), Some(7.0));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[doc(alias = "getLastTimestamp")]
    #[must_use]
    pub fn last_timestamp(&self) -> Option<f64> {
        self.tracks
            .iter()
            .filter_map(MidiMessageSequence::end_time)
            .max_by(f64::total_cmp)
    }
}
