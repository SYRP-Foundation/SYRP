// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`MpeInstrumentListener`] and the events it hears.

use super::MpeInstrument;
use crate::MpeNote;

/// Hears about note and layout changes, in the role of JUCE's `MPEInstrument::Listener`.
/// Every method does nothing by default. They run synchronously on the thread that feeds the
/// instrument, usually the audio thread, so they must not allocate, lock or block.
/// ```
/// use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
/// use syrp_mpe::*;
/// #[derive(Default)]
/// struct Count(AtomicUsize);
/// impl MpeInstrumentListener for Count {
///     fn note_added(&self, _: &MpeNote) { self.0.fetch_add(1, Ordering::Relaxed); }
/// }
/// let count = Arc::new(Count::default());
/// let mut instrument = MpeInstrument::new();
/// instrument.add_listener(count.clone());
/// instrument.set_legacy_mode_enabled(1..=16, 2)?;
/// instrument.note_on(1, 60, MpeValue::max_value())?;
/// assert_eq!(count.0.load(Ordering::Relaxed), 1);
/// # Ok::<(), MpeError>(())
/// ```
#[doc(alias = "MPEInstrument::Listener")]
pub trait MpeInstrumentListener: Send + Sync {
    /// A note started.
    #[doc(alias = "noteAdded")]
    fn note_added(&self, _note: &MpeNote) {}
    /// A sounding note's pressure changed.
    #[doc(alias = "notePressureChanged")]
    fn note_pressure_changed(&self, _note: &MpeNote) {}
    /// A sounding note's pitch bend changed: its own, its zone's, or a pitch-bend range.
    #[doc(alias = "notePitchbendChanged")]
    fn note_pitchbend_changed(&self, _note: &MpeNote) {}
    /// A sounding note's timbre changed.
    #[doc(alias = "noteTimbreChanged")]
    fn note_timbre_changed(&self, _note: &MpeNote) {}
    /// A note's key or pedal state changed and it still sounds.
    #[doc(alias = "noteKeyStateChanged")]
    fn note_key_state_changed(&self, _note: &MpeNote) {}
    /// A note ended. Its key state is [`MpeKeyState::Off`](crate::MpeKeyState::Off).
    #[doc(alias = "noteReleased")]
    fn note_released(&self, _note: &MpeNote) {}
    /// The zone layout or the legacy mode settings changed.
    #[doc(alias = "zoneLayoutChanged")]
    fn zone_layout_changed(&self) {}
}

/// Which listener method a changed note goes to.
#[derive(Clone, Copy)]
pub(super) enum Event {
    Added,
    Pressure,
    Pitchbend,
    Timbre,
    KeyState,
    Released,
}

impl MpeInstrument {
    pub(super) fn report(&self, event: Event, note: &MpeNote) {
        for listener in &self.listeners {
            match event {
                Event::Added => listener.note_added(note),
                Event::Pressure => listener.note_pressure_changed(note),
                Event::Pitchbend => listener.note_pitchbend_changed(note),
                Event::Timbre => listener.note_timbre_changed(note),
                Event::KeyState => listener.note_key_state_changed(note),
                Event::Released => listener.note_released(note),
            }
        }
    }
}
