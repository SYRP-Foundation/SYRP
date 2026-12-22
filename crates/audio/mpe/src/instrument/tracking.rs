// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`MpeTrackingMode`]: which notes of a shared channel its expression messages reach.

use super::listener::Event;
use super::{Entry, MpeInstrument};
use crate::MpeNote;

/// Which of several notes on one channel a pressure, pitch-bend or timbre message changes,
/// in the role of JUCE's `MPEInstrument::TrackingMode`.
/// ```
/// use syrp_mpe::MpeTrackingMode;
/// assert_eq!(MpeTrackingMode::default(), MpeTrackingMode::LastNotePlayed);
/// ```
#[doc(alias = "TrackingMode")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MpeTrackingMode {
    /// The newest note still sounding, by key or by pedal.
    #[doc(alias = "lastNotePlayedOnChannel")]
    #[default]
    LastNotePlayed,
    /// The lowest note whose key is down.
    #[doc(alias = "lowestNoteOnChannel")]
    LowestNote,
    /// The highest note whose key is down.
    #[doc(alias = "highestNoteOnChannel")]
    HighestNote,
    /// Every note still sounding, by key or by pedal.
    #[doc(alias = "allNotesOnChannel")]
    AllNotes,
}

impl MpeInstrument {
    /// Chooses which notes on a channel its pressure messages change.
    /// ```
    /// use syrp_mpe::{MpeInstrument, MpeTrackingMode};
    /// MpeInstrument::new().set_pressure_tracking_mode(MpeTrackingMode::AllNotes);
    /// ```
    #[doc(alias = "setPressureTrackingMode")]
    pub fn set_pressure_tracking_mode(&mut self, mode: MpeTrackingMode) {
        self.pressure_mode = mode;
    }

    /// Chooses which notes on a channel its pitch-bend messages change.
    /// ```
    /// use syrp_mpe::{MpeInstrument, MpeTrackingMode};
    /// MpeInstrument::new().set_pitchbend_tracking_mode(MpeTrackingMode::LowestNote);
    /// ```
    #[doc(alias = "setPitchbendTrackingMode")]
    pub fn set_pitchbend_tracking_mode(&mut self, mode: MpeTrackingMode) {
        self.pitchbend_mode = mode;
    }

    /// Chooses which notes on a channel its timbre messages change.
    /// ```
    /// use syrp_mpe::{MpeInstrument, MpeTrackingMode};
    /// MpeInstrument::new().set_timbre_tracking_mode(MpeTrackingMode::HighestNote);
    /// ```
    #[doc(alias = "setTimbreTrackingMode")]
    pub fn set_timbre_tracking_mode(&mut self, mode: MpeTrackingMode) {
        self.timbre_mode = mode;
    }

    /// Edits the notes a pressure, pitch-bend or timbre message on `channel` reaches.
    pub(super) fn change_tracked(
        &mut self,
        channel: u8,
        mode: MpeTrackingMode,
        event: Event,
        edit: impl Fn(&mut MpeNote),
    ) {
        if self.is_master_channel(channel) {
            self.for_controlled_notes(channel, |this, i| this.change(i, event, &edit));
            return;
        }
        let on_channel =
            |(i, e): (usize, &Entry)| (e.note.channel == channel).then_some((i, e.note));
        let mut found = self.notes.iter().enumerate().filter_map(on_channel);
        let key_down = |(_, note): &(usize, MpeNote)| note.key_state.is_key_down();
        let picked = match mode {
            MpeTrackingMode::LastNotePlayed => found.next_back(),
            MpeTrackingMode::LowestNote => {
                found.filter(key_down).min_by_key(|(_, n)| n.initial_note)
            }
            MpeTrackingMode::HighestNote => {
                found.filter(key_down).max_by_key(|(_, n)| n.initial_note)
            }
            MpeTrackingMode::AllNotes => {
                for i in 0..self.notes.len() {
                    if self.notes[i].note.channel == channel {
                        self.change(i, event, &edit);
                    }
                }
                None
            }
        };
        if let Some((i, _)) = picked {
            self.change(i, event, edit);
        }
    }
}
