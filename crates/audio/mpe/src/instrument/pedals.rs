// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The sustain and sostenuto pedals of [`MpeInstrument`].

use super::{MpeInstrument, index};
use crate::MpeError;

/// The pedals.
#[derive(Clone, Copy)]
enum Pedal {
    Sustain,
    Sostenuto,
}

impl MpeInstrument {
    /// Moves the sustain pedal of the zone whose master is `channel`; other channels do
    /// nothing. In legacy mode it holds the notes of `channel`. A bad channel is
    /// [`MpeError::ValueOutOfRange`].
    /// ```
    /// use syrp_mpe::{MpeInstrument, MpeKeyState, MpeValue};
    /// let mut instrument = MpeInstrument::new();
    /// instrument.set_legacy_mode_enabled(1..=16, 2)?;
    /// instrument.sustain_pedal(1, true)?;
    /// instrument.note_on(1, 60, MpeValue::max_value())?;
    /// instrument.note_off(1, 60, MpeValue::min_value())?;
    /// assert_eq!(instrument.note(0).unwrap().key_state(), MpeKeyState::Sustained);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "sustainPedal")]
    pub fn sustain_pedal(&mut self, channel: u8, is_down: bool) -> Result<(), MpeError> {
        self.move_pedal(Pedal::Sustain, channel, is_down)
    }

    /// Moves the sostenuto pedal, as [`sustain_pedal`](Self::sustain_pedal) moves the sustain
    /// pedal. It holds only the notes whose keys are down when it is pressed.
    /// ```
    /// use syrp_mpe::{MpeInstrument, MpeKeyState, MpeValue};
    /// let mut instrument = MpeInstrument::new();
    /// instrument.set_legacy_mode_enabled(1..=16, 2)?;
    /// instrument.note_on(1, 60, MpeValue::max_value())?;
    /// instrument.sostenuto_pedal(1, true)?;
    /// instrument.note_on(1, 62, MpeValue::max_value())?;
    /// assert_eq!(instrument.note(0).unwrap().key_state(), MpeKeyState::KeyDownAndSustained);
    /// assert_eq!(instrument.note(1).unwrap().key_state(), MpeKeyState::KeyDown);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "sostenutoPedal")]
    pub fn sostenuto_pedal(&mut self, channel: u8, is_down: bool) -> Result<(), MpeError> {
        self.move_pedal(Pedal::Sostenuto, channel, is_down)
    }

    fn move_pedal(&mut self, pedal: Pedal, channel: u8, is_down: bool) -> Result<(), MpeError> {
        let state = &mut self.channels[index(channel)?];
        let was_down = match pedal {
            Pedal::Sustain => std::mem::replace(&mut state.sustain, is_down),
            Pedal::Sostenuto => std::mem::replace(&mut state.sostenuto, is_down),
        };
        if was_down == is_down {
            return Ok(());
        }
        self.for_controlled_notes(channel, |this, i| {
            let entry = &mut this.notes[i];
            let key_down = entry.note.key_state.is_key_down();
            match pedal {
                Pedal::Sustain => entry.sustain = is_down,
                Pedal::Sostenuto => entry.sostenuto = is_down && key_down,
            }
            this.update_key_state(i, key_down);
        });
        Ok(())
    }
}
