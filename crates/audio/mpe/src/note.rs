// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`MpeNote`]: the state of one sounding note, and its [`MpeKeyState`].

use crate::{MpeError, MpeValue};

/// Why a note is sounding, in the role of JUCE's `MPENote::KeyState`.
/// ```
/// use syrp_mpe::MpeKeyState;
/// assert!(MpeKeyState::KeyDownAndSustained.is_key_down());
/// assert!(!MpeKeyState::Sustained.is_key_down());
/// ```
#[doc(alias = "KeyState")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MpeKeyState {
    /// The key is up and no pedal holds the note: it has ended.
    #[default]
    Off,
    /// The key is held.
    KeyDown,
    /// The key is up, but a sustain or sostenuto pedal holds the note.
    Sustained,
    /// The key is held and a pedal would keep the note after its release.
    KeyDownAndSustained,
}

impl MpeKeyState {
    /// The state for a key and pedal position.
    /// ```
    /// use syrp_mpe::MpeKeyState;
    /// assert_eq!(MpeKeyState::from_parts(false, true), MpeKeyState::Sustained);
    /// ```
    #[must_use]
    pub const fn from_parts(key_down: bool, sustained: bool) -> Self {
        match (key_down, sustained) {
            (false, false) => MpeKeyState::Off,
            (true, false) => MpeKeyState::KeyDown,
            (false, true) => MpeKeyState::Sustained,
            (true, true) => MpeKeyState::KeyDownAndSustained,
        }
    }

    /// True while the key is held.
    /// ```
    /// assert!(syrp_mpe::MpeKeyState::KeyDown.is_key_down());
    /// ```
    #[must_use]
    pub const fn is_key_down(self) -> bool {
        matches!(
            self,
            MpeKeyState::KeyDown | MpeKeyState::KeyDownAndSustained
        )
    }

    /// True while a pedal holds the note.
    /// ```
    /// assert!(syrp_mpe::MpeKeyState::Sustained.is_sustained());
    /// ```
    #[must_use]
    pub const fn is_sustained(self) -> bool {
        matches!(
            self,
            MpeKeyState::Sustained | MpeKeyState::KeyDownAndSustained
        )
    }
}

/// One note and its expression, in the role of JUCE's `MPENote`. A plain `Copy` value.
///
/// Two notes are the same sounding note when their [`note_id`](Self::note_id)s match; `==`
/// compares every field (Syrp's choice: JUCE's operator compares ids only). There is no
/// "invalid note" value: lookups return `Option`.
/// ```
/// use syrp_mpe::{MpeNote, MpeValue};
/// let note = MpeNote::new(1, 2, 69, MpeValue::max_value())?.with_total_pitchbend_semitones(12.0)?;
/// assert_eq!(note.frequency_hz(440.0), 880.0);
/// # Ok::<(), syrp_mpe::MpeError>(())
/// ```
#[doc(alias = "MPENote")]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MpeNote {
    pub(crate) note_id: u16,
    pub(crate) channel: u8,
    pub(crate) initial_note: u8,
    pub(crate) note_on_velocity: MpeValue,
    pub(crate) pitchbend: MpeValue,
    pub(crate) pressure: MpeValue,
    pub(crate) initial_timbre: MpeValue,
    pub(crate) timbre: MpeValue,
    pub(crate) note_off_velocity: MpeValue,
    pub(crate) total_pitchbend_semitones: f64,
    pub(crate) key_state: MpeKeyState,
}

impl MpeNote {
    /// A note whose key has just gone down on `channel` (1 to 16) with note number
    /// `initial_note` (0 to 127), else [`MpeError::ValueOutOfRange`]. Pitch bend, pressure and
    /// timbre start at the centre, the release velocity at the minimum. Channels 1 and 16 are
    /// accepted because each can be a member channel when the other zone is off.
    /// ```
    /// use syrp_mpe::{MpeKeyState, MpeNote, MpeValue};
    /// let note = MpeNote::new(7, 2, 60, MpeValue::max_value())?;
    /// assert_eq!((note.note_id(), note.key_state()), (7, MpeKeyState::KeyDown));
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    pub fn new(
        note_id: u16,
        channel: u8,
        initial_note: u8,
        velocity: MpeValue,
    ) -> Result<Self, MpeError> {
        if !(1..=16).contains(&channel) || initial_note > 127 {
            return Err(MpeError::ValueOutOfRange);
        }
        Ok(MpeNote {
            note_id,
            channel,
            initial_note,
            note_on_velocity: velocity,
            pitchbend: MpeValue::centre_value(),
            pressure: MpeValue::centre_value(),
            initial_timbre: MpeValue::centre_value(),
            timbre: MpeValue::centre_value(),
            note_off_velocity: MpeValue::min_value(),
            total_pitchbend_semitones: 0.0,
            key_state: MpeKeyState::KeyDown,
        })
    }

    /// The note with this per-note pitch bend. The total is separate: see
    /// [`with_total_pitchbend_semitones`](Self::with_total_pitchbend_semitones).
    /// ```
    /// # use syrp_mpe::{MpeNote, MpeValue};
    /// # let note = MpeNote::new(1, 2, 60, MpeValue::max_value())?;
    /// assert_eq!(note.with_pitchbend(MpeValue::min_value()).pitchbend(), MpeValue::min_value());
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[must_use]
    pub fn with_pitchbend(mut self, value: MpeValue) -> Self {
        self.pitchbend = value;
        self
    }

    /// The note with this pressure.
    /// ```
    /// # use syrp_mpe::{MpeNote, MpeValue};
    /// # let note = MpeNote::new(1, 2, 60, MpeValue::max_value())?;
    /// assert_eq!(note.with_pressure(MpeValue::min_value()).pressure(), MpeValue::min_value());
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[must_use]
    pub fn with_pressure(mut self, value: MpeValue) -> Self {
        self.pressure = value;
        self
    }

    /// The note with this timbre, both now and at its start.
    /// ```
    /// # use syrp_mpe::{MpeNote, MpeValue};
    /// # let note = MpeNote::new(1, 2, 60, MpeValue::max_value())?;
    /// let note = note.with_initial_timbre(MpeValue::min_value());
    /// assert_eq!((note.timbre(), note.initial_timbre()), (MpeValue::min_value(), MpeValue::min_value()));
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[must_use]
    pub fn with_initial_timbre(mut self, value: MpeValue) -> Self {
        self.initial_timbre = value;
        self.timbre = value;
        self
    }

    /// The note with this effective pitch bend in semitones. A value that is not finite is
    /// [`MpeError::ValueOutOfRange`].
    /// ```
    /// # use syrp_mpe::{MpeNote, MpeValue};
    /// # let note = MpeNote::new(1, 2, 60, MpeValue::max_value())?;
    /// assert_eq!(note.with_total_pitchbend_semitones(-0.5)?.total_pitchbend_semitones(), -0.5);
    /// assert!(note.with_total_pitchbend_semitones(f64::NAN).is_err());
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    pub fn with_total_pitchbend_semitones(mut self, semitones: f64) -> Result<Self, MpeError> {
        if !semitones.is_finite() {
            return Err(MpeError::ValueOutOfRange);
        }
        self.total_pitchbend_semitones = semitones;
        Ok(self)
    }

    /// The id that tells this note from every other note sounding at the same time.
    /// ```
    /// # use syrp_mpe::{MpeNote, MpeValue};
    /// assert_eq!(MpeNote::new(9, 2, 60, MpeValue::max_value())?.note_id(), 9);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "noteID")]
    #[must_use]
    pub fn note_id(&self) -> u16 {
        self.note_id
    }

    /// The MIDI channel the note plays on, 1 to 16.
    /// ```
    /// # use syrp_mpe::{MpeNote, MpeValue};
    /// assert_eq!(MpeNote::new(9, 2, 60, MpeValue::max_value())?.channel(), 2);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "midiChannel")]
    #[must_use]
    pub fn channel(&self) -> u8 {
        self.channel
    }

    /// The note number of the note on, 0 to 127.
    /// ```
    /// # use syrp_mpe::{MpeNote, MpeValue};
    /// assert_eq!(MpeNote::new(9, 2, 60, MpeValue::max_value())?.initial_note(), 60);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "initialNote")]
    #[must_use]
    pub fn initial_note(&self) -> u8 {
        self.initial_note
    }

    /// The velocity of the note on (the strike).
    /// ```
    /// # use syrp_mpe::{MpeNote, MpeValue};
    /// let note = MpeNote::new(9, 2, 60, MpeValue::max_value())?;
    /// assert_eq!(note.note_on_velocity(), MpeValue::max_value());
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "noteOnVelocity")]
    #[must_use]
    pub fn note_on_velocity(&self) -> MpeValue {
        self.note_on_velocity
    }

    /// The per-note pitch bend, without the zone's ranges or master bend.
    /// [`total_pitchbend_semitones`](Self::total_pitchbend_semitones) is usually what a
    /// synthesiser needs.
    /// ```
    /// # use syrp_mpe::{MpeNote, MpeValue};
    /// let note = MpeNote::new(9, 2, 60, MpeValue::max_value())?;
    /// assert_eq!(note.pitchbend(), MpeValue::centre_value());
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[must_use]
    pub fn pitchbend(&self) -> MpeValue {
        self.pitchbend
    }

    /// The pressure on the key.
    /// ```
    /// # use syrp_mpe::{MpeNote, MpeValue};
    /// let note = MpeNote::new(9, 2, 60, MpeValue::max_value())?;
    /// assert_eq!(note.pressure(), MpeValue::centre_value());
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[must_use]
    pub fn pressure(&self) -> MpeValue {
        self.pressure
    }

    /// The timbre when the note started.
    /// ```
    /// # use syrp_mpe::{MpeNote, MpeValue};
    /// let note = MpeNote::new(9, 2, 60, MpeValue::max_value())?;
    /// assert_eq!(note.initial_timbre(), MpeValue::centre_value());
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "initialTimbre")]
    #[must_use]
    pub fn initial_timbre(&self) -> MpeValue {
        self.initial_timbre
    }

    /// The current timbre, the third expression dimension (controller 74).
    /// ```
    /// # use syrp_mpe::{MpeNote, MpeValue};
    /// let note = MpeNote::new(9, 2, 60, MpeValue::max_value())?;
    /// assert_eq!(note.timbre(), MpeValue::centre_value());
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[must_use]
    pub fn timbre(&self) -> MpeValue {
        self.timbre
    }

    /// The release velocity (the lift). The minimum until the key goes up.
    /// ```
    /// # use syrp_mpe::{MpeNote, MpeValue};
    /// let note = MpeNote::new(9, 2, 60, MpeValue::max_value())?;
    /// assert_eq!(note.note_off_velocity(), MpeValue::min_value());
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "noteOffVelocity")]
    #[must_use]
    pub fn note_off_velocity(&self) -> MpeValue {
        self.note_off_velocity
    }

    /// The effective pitch bend relative to [`initial_note`](Self::initial_note), in
    /// semitones: the per-note bend and the zone's master bend, each scaled by its range.
    /// ```
    /// # use syrp_mpe::{MpeNote, MpeValue};
    /// let note = MpeNote::new(9, 2, 60, MpeValue::max_value())?;
    /// assert_eq!(note.total_pitchbend_semitones(), 0.0);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "totalPitchbendInSemitones")]
    #[must_use]
    pub fn total_pitchbend_semitones(&self) -> f64 {
        self.total_pitchbend_semitones
    }

    /// Whether the key is down and whether a pedal holds the note.
    /// ```
    /// # use syrp_mpe::{MpeNote, MpeValue};
    /// assert!(MpeNote::new(9, 2, 60, MpeValue::max_value())?.key_state().is_key_down());
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "keyState")]
    #[must_use]
    pub fn key_state(&self) -> MpeKeyState {
        self.key_state
    }

    /// The sounding frequency in hertz, from the initial note and the total pitch bend, in
    /// equal temperament with A4 (note 69) at `a4_hz`.
    /// ```
    /// # use syrp_mpe::{MpeNote, MpeValue};
    /// assert_eq!(MpeNote::new(9, 2, 57, MpeValue::max_value())?.frequency_hz(440.0), 220.0);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "getFrequencyInHertz")]
    #[must_use]
    pub fn frequency_hz(&self, a4_hz: f64) -> f64 {
        let semitones = f64::from(self.initial_note) - 69.0 + self.total_pitchbend_semitones;
        a4_hz * (semitones / 12.0).exp2()
    }
}
