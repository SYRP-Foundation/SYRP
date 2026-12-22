// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Finding notes in [`MpeInstrument`].

use super::MpeInstrument;
use crate::MpeNote;

impl MpeInstrument {
    /// The sounding note that started on `channel` with note number `initial_note`.
    /// ```
    /// assert_eq!(syrp_mpe::MpeInstrument::new().note_on_channel(2, 60), None);
    /// ```
    #[doc(alias = "getNote")]
    #[must_use]
    pub fn note_on_channel(&self, channel: u8, initial_note: u8) -> Option<MpeNote> {
        self.note(self.position(channel, initial_note)?)
    }

    /// The sounding note with this [`note_id`](MpeNote::note_id).
    /// ```
    /// assert_eq!(syrp_mpe::MpeInstrument::new().note_with_id(1), None);
    /// ```
    #[doc(alias = "getNoteWithID")]
    #[must_use]
    pub fn note_with_id(&self, note_id: u16) -> Option<MpeNote> {
        self.notes().find(|note| note.note_id == note_id)
    }

    /// The newest note on `channel` whose key is down.
    /// ```
    /// assert_eq!(syrp_mpe::MpeInstrument::new().most_recent_note(2), None);
    /// ```
    #[doc(alias = "getMostRecentNote")]
    #[must_use]
    pub fn most_recent_note(&self, channel: u8) -> Option<MpeNote> {
        self.notes()
            .rfind(|note| note.channel == channel && note.key_state.is_key_down())
    }

    /// The newest sounding note, on any channel, that is not `other` (compared by id).
    /// ```
    /// # use syrp_mpe::{MpeInstrument, MpeNote, MpeValue};
    /// let other = MpeNote::new(1, 2, 60, MpeValue::max_value())?;
    /// assert_eq!(MpeInstrument::new().most_recent_note_other_than(&other), None);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "getMostRecentNoteOtherThan")]
    #[must_use]
    pub fn most_recent_note_other_than(&self, other: &MpeNote) -> Option<MpeNote> {
        self.notes().rfind(|note| note.note_id != other.note_id)
    }
}
