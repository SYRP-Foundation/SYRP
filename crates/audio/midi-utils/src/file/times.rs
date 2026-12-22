// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Tempo, time signature and key signature events, and converting ticks to seconds.

use syrp_midi::{MidiData, MidiMessage};

use super::read::into_sequence;
use super::{MidiFile, MidiFileError, TimeFormat};
use crate::message::tempo_seconds_per_quarter_note;
use crate::sequence::MidiMessageSequence;

/// The length of a quarter note until the first tempo event: 120 per minute.
const DEFAULT_SECONDS_PER_QUARTER: f64 = 0.5;

/// A stretch of constant tempo.
struct Segment {
    start_tick: f64,
    start_seconds: f64,
    seconds_per_tick: f64,
}

impl MidiFile {
    /// Adds every tempo event of every track to `dest`, in time order.
    /// ```
    /// use syrp_midi_utils::{MidiMessageSequence, file::MidiFile, message};
    /// let mut track = MidiMessageSequence::new();
    /// track.add_event(message::tempo_meta_event(400_000)?, 0.0)?;
    /// track.add_event(message::end_of_track(), 0.0)?;
    /// let mut file = MidiFile::new();
    /// file.add_track(&track);
    /// let mut tempos = MidiMessageSequence::new();
    /// file.find_all_tempo_events(&mut tempos)?;
    /// assert_eq!(tempos.len(), 1);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[doc(alias = "findAllTempoEvents")]
    pub fn find_all_tempo_events(
        &self,
        dest: &mut MidiMessageSequence,
    ) -> Result<(), MidiFileError> {
        self.find_all_meta(0x51, dest)
    }

    /// Adds every time signature event of every track to `dest`, in time order.
    /// ```
    /// use syrp_midi_utils::{MidiMessageSequence, file::MidiFile};
    /// let mut found = MidiMessageSequence::new();
    /// MidiFile::new().find_all_time_sig_events(&mut found)?;
    /// assert!(found.is_empty());
    /// # Ok::<(), syrp_midi_utils::file::MidiFileError>(())
    /// ```
    #[doc(alias = "findAllTimeSigEvents")]
    pub fn find_all_time_sig_events(
        &self,
        dest: &mut MidiMessageSequence,
    ) -> Result<(), MidiFileError> {
        self.find_all_meta(0x58, dest)
    }

    /// Adds every key signature event of every track to `dest`, in time order.
    /// ```
    /// use syrp_midi_utils::{MidiMessageSequence, file::MidiFile};
    /// let mut found = MidiMessageSequence::new();
    /// MidiFile::new().find_all_key_sig_events(&mut found)?;
    /// assert!(found.is_empty());
    /// # Ok::<(), syrp_midi_utils::file::MidiFileError>(())
    /// ```
    #[doc(alias = "findAllKeySigEvents")]
    pub fn find_all_key_sig_events(
        &self,
        dest: &mut MidiMessageSequence,
    ) -> Result<(), MidiFileError> {
        self.find_all_meta(0x59, dest)
    }

    /// Replaces every timestamp, taken as ticks, with seconds from the start of the file.
    ///
    /// With ticks per quarter note, the tempo events of all tracks form one tempo map for the
    /// whole file, at 120 quarter notes per minute before the first one. With an SMPTE time
    /// format, tempo events have no effect, and 29 frames per second means 30 drop-frame, a
    /// rate of 30000/1001. Call this once, and not before [`write_to`](Self::write_to), which
    /// needs ticks.
    /// ```
    /// use syrp_midi_utils::{MidiMessageSequence, file::MidiFile, message};
    /// let mut track = MidiMessageSequence::new();
    /// track.add_event(message::end_of_track(), 960.0)?;
    /// let mut file = MidiFile::new();
    /// file.set_ticks_per_quarter_note(480)?;
    /// file.add_track(&track);
    /// file.convert_timestamp_ticks_to_seconds();
    /// assert_eq!(file.last_timestamp(), Some(1.0));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[doc(alias = "convertTimestampTicksToSeconds")]
    pub fn convert_timestamp_ticks_to_seconds(&mut self) {
        let segments = self.tempo_map();
        for track in &mut self.tracks {
            for i in 0..track.len() {
                if let Some(message) = track.message_mut(i) {
                    message.set_timestamp(seconds_at(&segments, message.timestamp()));
                }
            }
        }
    }

    fn find_all_meta(&self, kind: u8, dest: &mut MidiMessageSequence) -> Result<(), MidiFileError> {
        let found: Vec<MidiMessage> = self
            .tracks
            .iter()
            .flatten()
            .map(|e| e.message())
            .filter(|m| m.meta_type() == Some(kind))
            .cloned()
            .collect();
        dest.add_sequence(&into_sequence(found)?, 0.0)?;
        Ok(())
    }

    /// The tempo segments in time order; never empty.
    fn tempo_map(&self) -> Vec<Segment> {
        let first = |seconds_per_tick| Segment {
            start_tick: 0.0,
            start_seconds: 0.0,
            seconds_per_tick,
        };
        let ticks_per_quarter = match self.time_format {
            TimeFormat::TicksPerQuarterNote(ticks) => f64::from(ticks),
            TimeFormat::Smpte {
                frames_per_second,
                ticks_per_frame,
            } => {
                let seconds_per_frame = match frames_per_second {
                    29 => 1001.0 / 30_000.0,
                    fps => 1.0 / f64::from(fps),
                };
                return vec![first(seconds_per_frame / f64::from(ticks_per_frame))];
            }
        };
        let mut tempos: Vec<(f64, f64)> = self
            .tracks
            .iter()
            .flatten()
            .filter_map(|e| Some((e.time(), tempo_seconds_per_quarter_note(e.message())?)))
            // A tempo of 0 would stop time.
            .filter(|(_, seconds)| *seconds > 0.0)
            .collect();
        tempos.sort_by(|a, b| a.0.total_cmp(&b.0));

        let mut segments = vec![first(DEFAULT_SECONDS_PER_QUARTER / ticks_per_quarter)];
        for (tick, seconds_per_quarter) in tempos {
            let start_seconds = seconds_at(&segments, tick);
            segments.push(Segment {
                start_tick: tick,
                start_seconds,
                seconds_per_tick: seconds_per_quarter / ticks_per_quarter,
            });
        }
        segments
    }
}

/// The time of `tick` under `segments`, using the last segment that starts at or before it.
fn seconds_at(segments: &[Segment], tick: f64) -> f64 {
    let after = segments.partition_point(|s| s.start_tick <= tick);
    let segment = &segments[after.saturating_sub(1)];
    segment.start_seconds + (tick - segment.start_tick) * segment.seconds_per_tick
}
