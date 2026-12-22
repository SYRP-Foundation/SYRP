// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The MIDI events that [`MpeInstrument`] follows.

use syrp_midi::{MidiData, MidiMessageKind};

use super::listener::Event;
use super::{Entry, MpeInstrument, index};
use crate::{MpeError, MpeKeyState, MpeNote, MpeValue};

const SUSTAIN: u8 = 64;
const SOSTENUTO: u8 = 66;
const TIMBRE: u8 = 74;
const ALL_SOUND_OFF: u8 = 120;
const ALL_NOTES_OFF: u8 = 123;

impl MpeInstrument {
    /// Follows one MIDI message: notes, pitch bend, channel and poly pressure, controllers 64
    /// (sustain), 66 (sostenuto) and 74 (timbre), and the RPNs that
    /// [`MpeZoneLayout::process_next_midi_event`](crate::MpeZoneLayout::process_next_midi_event) reads. A note on with velocity 0 is a note
    /// off with release velocity 64. Controllers 120 (all sound off) and 123 (all notes off)
    /// act on a zone from its master channel, or on their channel in legacy mode; 123 leaves
    /// notes to the pedals (Syrp's choice). Everything else is ignored.
    ///
    /// When RPN 6 changes the zones, notes end only on the channels that changed zone or role
    /// (MPE specification); a new pitch-bend range rescales the playing notes. The only error
    /// is [`MpeError::NoteTableFull`], which drops the new note.
    /// ```
    /// use syrp_midi::MidiMessage;
    /// let mut instrument = syrp_mpe::MpeInstrument::new();
    /// for (controller, value) in [(101, 0), (100, 6), (6, 15)] {
    ///     let message = MidiMessage::controller(1, controller, value).unwrap();
    ///     instrument.process_next_midi_event(&message)?;
    /// }
    /// assert!(instrument.is_member_channel(16));
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "processNextMidiEvent")]
    pub fn process_next_midi_event(&mut self, message: &impl MidiData) -> Result<(), MpeError> {
        let Some(channel) = message.channel() else {
            return Ok(());
        };
        match (message.kind(), message.bytes()) {
            (MidiMessageKind::NoteOn, &[_, note, velocity]) => {
                self.note_on(channel, note, MpeValue::from_7bit(velocity)?)
            }
            (MidiMessageKind::NoteOff, &[status, note, velocity]) => {
                let velocity = if status & 0xF0 == 0x90 { 64 } else { velocity };
                self.note_off(channel, note, MpeValue::from_7bit(velocity)?)
            }
            (MidiMessageKind::PolyPressure, &[_, note, value]) => {
                self.poly_pressure(channel, note, MpeValue::from_7bit(value)?)
            }
            (MidiMessageKind::ChannelPressure, &[_, value]) => {
                self.pressure(channel, MpeValue::from_7bit(value)?)
            }
            (MidiMessageKind::PitchBend, _) => match message.pitch_bend_value() {
                Some(value) => self.pitchbend(channel, MpeValue::from_14bit(value)?),
                None => Ok(()),
            },
            (MidiMessageKind::Controller, &[_, SUSTAIN, value]) => {
                self.sustain_pedal(channel, value >= 64)
            }
            (MidiMessageKind::Controller, &[_, SOSTENUTO, value]) => {
                self.sostenuto_pedal(channel, value >= 64)
            }
            (MidiMessageKind::Controller, &[_, TIMBRE, value]) => {
                self.timbre(channel, MpeValue::from_7bit(value)?)
            }
            (MidiMessageKind::Controller, &[_, ALL_SOUND_OFF, _]) => {
                self.for_controlled_notes(channel, Self::release);
                Ok(())
            }
            (MidiMessageKind::Controller, &[_, ALL_NOTES_OFF, _]) => {
                self.for_controlled_notes(channel, |this, i| {
                    this.key_up(i, MpeValue::centre_value());
                });
                Ok(())
            }
            (MidiMessageKind::Controller, _) => {
                self.follow_layout(message);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Starts a note, if notes can play on `channel`. Fails with
    /// [`MpeError::ValueOutOfRange`] for a bad channel or note number and
    /// [`MpeError::NoteTableFull`] when the table has no room; the note is then dropped.
    /// ```
    /// use syrp_mpe::{MpeInstrument, MpeValue};
    /// let mut instrument = MpeInstrument::new(); // no zones yet
    /// instrument.note_on(2, 60, MpeValue::max_value())?;
    /// assert_eq!(instrument.num_playing_notes(), 0);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "noteOn")]
    pub fn note_on(&mut self, channel: u8, note: u8, velocity: MpeValue) -> Result<(), MpeError> {
        let state = self.channels[index(channel)?];
        let mut note = MpeNote::new(0, channel, note, velocity)?
            .with_pitchbend(state.pitchbend)
            .with_pressure(state.pressure)
            .with_initial_timbre(state.timbre);
        let Some(control) = self.control_channel(channel) else {
            return Ok(());
        };
        if let Some(i) = self.position(channel, note.initial_note) {
            self.release(i);
        }
        if self.notes.len() >= self.capacity {
            return Err(MpeError::NoteTableFull);
        }
        let sustain = self.channels[usize::from(control - 1)].sustain;
        note.note_id = self.next_id();
        note.key_state = MpeKeyState::from_parts(true, sustain);
        note.total_pitchbend_semitones = self.total_pitchbend(&note);
        self.notes.push(Entry {
            note,
            sustain,
            sostenuto: false,
        });
        self.report(Event::Added, &note);
        Ok(())
    }

    /// Releases the key of a note. The note ends, or sounds on while a pedal holds it. Does
    /// nothing when that key is not down. A bad channel or note number is
    /// [`MpeError::ValueOutOfRange`].
    /// ```
    /// use syrp_mpe::{MpeInstrument, MpeValue};
    /// let mut instrument = MpeInstrument::new();
    /// instrument.set_legacy_mode_enabled(1..=16, 2)?;
    /// instrument.note_on(1, 60, MpeValue::max_value())?;
    /// instrument.note_off(1, 60, MpeValue::min_value())?;
    /// assert_eq!(instrument.num_playing_notes(), 0);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "noteOff")]
    pub fn note_off(&mut self, channel: u8, note: u8, velocity: MpeValue) -> Result<(), MpeError> {
        index(channel)?;
        if note > 127 {
            return Err(MpeError::ValueOutOfRange);
        }
        if let Some(i) = self.position(channel, note) {
            self.key_up(i, velocity);
        }
        Ok(())
    }

    /// Applies a pitch bend: per note on a member channel, to the whole zone on a master
    /// channel. A bad channel is [`MpeError::ValueOutOfRange`].
    /// ```
    /// use syrp_mpe::{MpeInstrument, MpeValue};
    /// let mut instrument = MpeInstrument::new();
    /// instrument.set_legacy_mode_enabled(1..=16, 2)?;
    /// instrument.pitchbend(1, MpeValue::min_value())?; // before the note
    /// instrument.note_on(1, 60, MpeValue::max_value())?;
    /// assert_eq!(instrument.note(0).unwrap().total_pitchbend_semitones(), -2.0);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    pub fn pitchbend(&mut self, channel: u8, value: MpeValue) -> Result<(), MpeError> {
        self.channels[index(channel)?].pitchbend = value;
        if self.is_master_channel(channel) {
            self.rescale_pitchbends();
        } else {
            self.change_tracked(channel, self.pitchbend_mode, Event::Pitchbend, |note| {
                note.pitchbend = value;
            });
        }
        Ok(())
    }

    /// Applies pressure: to the tracked notes of a member channel, or to every note of the
    /// zone on a master channel. A bad channel is [`MpeError::ValueOutOfRange`].
    /// ```
    /// use syrp_mpe::{MpeInstrument, MpeValue};
    /// let mut instrument = MpeInstrument::new();
    /// instrument.set_legacy_mode_enabled(1..=16, 2)?;
    /// instrument.note_on(1, 60, MpeValue::max_value())?;
    /// instrument.pressure(1, MpeValue::max_value())?;
    /// assert_eq!(instrument.note(0).unwrap().pressure(), MpeValue::max_value());
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    pub fn pressure(&mut self, channel: u8, value: MpeValue) -> Result<(), MpeError> {
        self.channels[index(channel)?].pressure = value;
        self.change_tracked(channel, self.pressure_mode, Event::Pressure, |note| {
            note.pressure = value;
        });
        Ok(())
    }

    /// Applies timbre (controller 74), as [`pressure`](Self::pressure) applies pressure.
    /// ```
    /// use syrp_mpe::{MpeInstrument, MpeValue};
    /// let mut instrument = MpeInstrument::new();
    /// instrument.set_legacy_mode_enabled(1..=16, 2)?;
    /// instrument.note_on(1, 60, MpeValue::max_value())?;
    /// instrument.timbre(1, MpeValue::max_value())?;
    /// assert_eq!(instrument.note(0).unwrap().initial_timbre(), MpeValue::centre_value());
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    pub fn timbre(&mut self, channel: u8, value: MpeValue) -> Result<(), MpeError> {
        self.channels[index(channel)?].timbre = value;
        self.change_tracked(channel, self.timbre_mode, Event::Timbre, |note| {
            note.timbre = value;
        });
        Ok(())
    }

    /// Applies pressure to the note with this channel and note number, if it sounds. A bad
    /// channel or note number is [`MpeError::ValueOutOfRange`].
    /// ```
    /// use syrp_mpe::{MpeInstrument, MpeValue};
    /// let mut instrument = MpeInstrument::new();
    /// instrument.set_legacy_mode_enabled(1..=16, 2)?;
    /// instrument.note_on(1, 60, MpeValue::max_value())?;
    /// instrument.poly_pressure(1, 60, MpeValue::max_value())?;
    /// assert_eq!(instrument.note(0).unwrap().pressure(), MpeValue::max_value());
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "polyAftertouch")]
    pub fn poly_pressure(
        &mut self,
        channel: u8,
        note: u8,
        value: MpeValue,
    ) -> Result<(), MpeError> {
        index(channel)?;
        if note > 127 {
            return Err(MpeError::ValueOutOfRange);
        }
        if let Some(i) = self.position(channel, note) {
            self.change(i, Event::Pressure, |note| note.pressure = value);
        }
        Ok(())
    }
}
