// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`MpeInstrument`]: follows a MIDI stream and keeps the state of every sounding note.
//!
//! ```
//! use syrp_midi::MidiMessage;
//! use syrp_mpe::{MpeInstrument, MpeZoneLayout};
//! let mut layout = MpeZoneLayout::new();
//! layout.set_lower_zone(15, 48, 2)?;
//! let mut instrument = MpeInstrument::new();
//! instrument.set_zone_layout(&layout);
//! instrument.process_next_midi_event(&MidiMessage::note_on(2, 60, 100).unwrap())?;
//! instrument.process_next_midi_event(&MidiMessage::pitch_bend(2, 16383).unwrap())?;
//! assert_eq!(instrument.note(0).unwrap().total_pitchbend_semitones(), 48.0);
//! # Ok::<(), syrp_mpe::MpeError>(())
//! ```

use std::fmt;
use std::ops::RangeInclusive;
use std::sync::Arc;

use syrp_midi::MidiData;

use crate::zone::MAX_PITCHBEND_RANGE;
use crate::{MpeError, MpeKeyState, MpeNote, MpeValue, MpeZone, MpeZoneKind, MpeZoneLayout};

mod events;
mod listener;
mod lookup;
mod pedals;
mod tracking;

pub use listener::MpeInstrumentListener;
pub use tracking::MpeTrackingMode;

use listener::Event;

/// How many notes [`MpeInstrument::new`] makes room for.
pub const DEFAULT_NOTE_CAPACITY: usize = 128;
/// One note per key and channel: the most an instrument can ever track.
pub const MAX_NOTE_CAPACITY: usize = 16 * 128;

/// What a channel is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Unused,
    Master(MpeZoneKind),
    Member(MpeZoneKind),
    Legacy,
}

/// The last values seen on one channel, kept while no note plays because they are a new
/// note's starting point. Master channels use `pitchbend` and the pedals.
#[derive(Clone, Copy)]
struct ChannelState {
    pitchbend: MpeValue,
    pressure: MpeValue,
    timbre: MpeValue,
    sustain: bool,
    sostenuto: bool,
}

const IDLE: ChannelState = ChannelState {
    pitchbend: MpeValue::centre_value(),
    pressure: MpeValue::min_value(),
    timbre: MpeValue::centre_value(),
    sustain: false,
    sostenuto: false,
};

/// A tracked note and which pedals hold it.
#[derive(Clone, Copy)]
struct Entry {
    note: MpeNote,
    sustain: bool,
    sostenuto: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct LegacyMode {
    first: u8,
    last: u8,
    pitchbend_range: u8,
}

impl LegacyMode {
    fn channels(channels: &RangeInclusive<u8>) -> Result<(u8, u8), MpeError> {
        let (first, last) = (*channels.start(), *channels.end());
        if first < 1 || last > 16 || channels.is_empty() {
            return Err(MpeError::ValueOutOfRange);
        }
        Ok((first, last))
    }

    fn check_range(semitones: u8) -> Result<(), MpeError> {
        if semitones > MAX_PITCHBEND_RANGE {
            return Err(MpeError::ValueOutOfRange);
        }
        Ok(())
    }
}

fn index(channel: u8) -> Result<usize, MpeError> {
    match channel {
        1..=16 => Ok(usize::from(channel - 1)),
        _ => Err(MpeError::ValueOutOfRange),
    }
}

/// Tracks the notes of an MPE device and their expression, in the role of JUCE's
/// `MPEInstrument`. It makes no sound: listeners or a synthesiser read its notes.
///
/// Feed it with [`process_next_midi_event`](Self::process_next_midi_event), or call the
/// methods it uses (`note_on`, `pitchbend`, ...). It starts with no zone, so set a layout
/// first, let MPE Configuration Messages in the stream do it, or enable legacy mode.
///
/// - Notes play on member channels. A new note takes the last pitch bend, pressure and
///   timbre of its channel, which are remembered while the channel is idle (MPE
///   specification). A note on for a key already sounding on that channel ends the old note.
/// - A message on a member channel changes the notes its [`MpeTrackingMode`] picks; on a
///   master channel, every note of the zone. The total pitch bend adds both.
/// - Pedals act on a zone, from its master channel. Sostenuto holds only the keys that are
///   down when it is pressed.
///
/// Notes live in a table of fixed size. Everything except the constructors, `add_listener`
/// and `remove_listener` is allocation-free. One thread owns the instrument (`&mut self`).
/// ```
/// use syrp_mpe::{MpeInstrument, MpeValue};
/// let mut instrument = MpeInstrument::new();
/// instrument.set_legacy_mode_enabled(1..=16, 2)?;
/// instrument.note_on(1, 60, MpeValue::max_value())?;
/// assert_eq!(instrument.num_playing_notes(), 1);
/// # Ok::<(), syrp_mpe::MpeError>(())
/// ```
#[doc(alias = "MPEInstrument")]
pub struct MpeInstrument {
    layout: MpeZoneLayout,
    legacy: Option<LegacyMode>,
    /// Oldest first. Never grows past `capacity`, so pushes never allocate.
    notes: Vec<Entry>,
    capacity: usize,
    last_id: u16,
    channels: [ChannelState; 16],
    pressure_mode: MpeTrackingMode,
    pitchbend_mode: MpeTrackingMode,
    timbre_mode: MpeTrackingMode,
    listeners: Vec<Arc<dyn MpeInstrumentListener>>,
}

impl fmt::Debug for MpeInstrument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MpeInstrument")
            .field("layout", &self.layout)
            .field("legacy_mode", &self.legacy_mode())
            .field("playing_notes", &self.notes.len())
            .field("capacity", &self.capacity)
            .field("listeners", &self.listeners.len())
            .finish_non_exhaustive()
    }
}

impl Default for MpeInstrument {
    fn default() -> Self {
        Self::new()
    }
}

impl MpeInstrument {
    /// An instrument without zones, for up to [`DEFAULT_NOTE_CAPACITY`] notes at once.
    /// ```
    /// assert!(!syrp_mpe::MpeInstrument::new().zone_layout().is_active());
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::with_table(
            Vec::with_capacity(DEFAULT_NOTE_CAPACITY),
            DEFAULT_NOTE_CAPACITY,
        )
    }

    /// An instrument for up to `notes` notes at once, at most [`MAX_NOTE_CAPACITY`] (more is
    /// never needed, so it is lowered to that). [`MpeError::OutOfMemory`] if the table cannot
    /// be allocated.
    /// ```
    /// use syrp_mpe::{MpeError, MpeInstrument, MpeValue};
    /// let mut instrument = MpeInstrument::with_capacity(1)?;
    /// instrument.set_legacy_mode_enabled(1..=16, 2)?;
    /// instrument.note_on(1, 60, MpeValue::max_value())?;
    /// assert_eq!(instrument.note_on(1, 61, MpeValue::max_value()), Err(MpeError::NoteTableFull));
    /// # Ok::<(), MpeError>(())
    /// ```
    pub fn with_capacity(notes: usize) -> Result<Self, MpeError> {
        let capacity = notes.min(MAX_NOTE_CAPACITY);
        let mut table = Vec::new();
        table
            .try_reserve_exact(capacity)
            .map_err(|_| MpeError::OutOfMemory)?;
        Ok(Self::with_table(table, capacity))
    }

    fn with_table(notes: Vec<Entry>, capacity: usize) -> Self {
        MpeInstrument {
            layout: MpeZoneLayout::new(),
            legacy: None,
            notes,
            capacity,
            last_id: 0,
            channels: [IDLE; 16],
            pressure_mode: MpeTrackingMode::default(),
            pitchbend_mode: MpeTrackingMode::default(),
            timbre_mode: MpeTrackingMode::default(),
            listeners: Vec::new(),
        }
    }

    /// The current zones. Not used while legacy mode is on.
    /// ```
    /// assert_eq!(syrp_mpe::MpeInstrument::new().zone_layout(), &syrp_mpe::MpeZoneLayout::new());
    /// ```
    #[doc(alias = "getZoneLayout")]
    #[must_use]
    pub fn zone_layout(&self) -> &MpeZoneLayout {
        &self.layout
    }

    /// Uses the zones of `layout` (not its listeners) and leaves legacy mode. Every playing
    /// note ends, and all channels forget their expression and pedals.
    /// ```
    /// use syrp_mpe::{MpeInstrument, MpeZoneLayout};
    /// let mut layout = MpeZoneLayout::new();
    /// layout.set_upper_zone(4, 48, 2)?;
    /// let mut instrument = MpeInstrument::new();
    /// instrument.set_zone_layout(&layout);
    /// assert!(instrument.is_member_channel(12));
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "setZoneLayout")]
    pub fn set_zone_layout(&mut self, layout: &MpeZoneLayout) {
        self.reset();
        self.legacy = None;
        self.layout = layout.clone();
        self.report_layout();
    }

    /// Plays notes on ordinary, non-MPE channels: those of `channel_range` (within 1 to 16),
    /// each with its own pitch bend of `pitchbend_range` semitones (0 to 96) either way.
    /// Playing notes end and the zones are ignored until
    /// [`set_zone_layout`](Self::set_zone_layout) ends legacy mode. Does nothing when legacy
    /// mode is already on. Bad arguments are [`MpeError::ValueOutOfRange`].
    ///
    /// Syrp's choices: pedals act on their own channel, since there is no master channel, and
    /// RPNs change neither the zones nor the pitch-bend range.
    /// ```
    /// let mut instrument = syrp_mpe::MpeInstrument::new();
    /// instrument.set_legacy_mode_enabled(1..=8, 12)?;
    /// assert_eq!(instrument.legacy_mode(), Some((1..=8, 12)));
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "enableLegacyMode")]
    pub fn set_legacy_mode_enabled(
        &mut self,
        channel_range: RangeInclusive<u8>,
        pitchbend_range: u8,
    ) -> Result<(), MpeError> {
        let (first, last) = LegacyMode::channels(&channel_range)?;
        LegacyMode::check_range(pitchbend_range)?;
        if self.legacy.is_none() {
            self.reset();
            self.legacy = Some(LegacyMode {
                first,
                last,
                pitchbend_range,
            });
            self.report_layout();
        }
        Ok(())
    }

    /// The channel range and pitch-bend range of legacy mode, or `None` when it is off.
    /// ```
    /// assert_eq!(syrp_mpe::MpeInstrument::new().legacy_mode(), None);
    /// ```
    #[doc(alias = "isLegacyModeEnabled")]
    #[doc(alias = "getLegacyModeChannelRange")]
    #[doc(alias = "getLegacyModePitchbendRange")]
    #[must_use]
    pub fn legacy_mode(&self) -> Option<(RangeInclusive<u8>, u8)> {
        self.legacy
            .map(|legacy| (legacy.first..=legacy.last, legacy.pitchbend_range))
    }

    /// Changes the channels of legacy mode; every playing note ends. Does nothing when legacy
    /// mode is off. A bad range is [`MpeError::ValueOutOfRange`].
    /// ```
    /// let mut instrument = syrp_mpe::MpeInstrument::new();
    /// instrument.set_legacy_mode_enabled(1..=16, 2)?;
    /// instrument.set_legacy_mode_channel_range(3..=3)?;
    /// assert!(!instrument.is_member_channel(1));
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "setLegacyModeChannelRange")]
    pub fn set_legacy_mode_channel_range(
        &mut self,
        channel_range: RangeInclusive<u8>,
    ) -> Result<(), MpeError> {
        let (first, last) = LegacyMode::channels(&channel_range)?;
        if let Some(legacy) = self.legacy {
            self.reset();
            self.legacy = Some(LegacyMode {
                first,
                last,
                ..legacy
            });
            self.report_layout();
        }
        Ok(())
    }

    /// Changes the pitch-bend range of legacy mode (0 to 96 semitones, else
    /// [`MpeError::ValueOutOfRange`]) and rescales the playing notes. Does nothing when legacy
    /// mode is off.
    /// ```
    /// let mut instrument = syrp_mpe::MpeInstrument::new();
    /// instrument.set_legacy_mode_enabled(1..=16, 2)?;
    /// instrument.set_legacy_mode_pitchbend_range(12)?;
    /// assert_eq!(instrument.legacy_mode(), Some((1..=16, 12)));
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "setLegacyModePitchbendRange")]
    pub fn set_legacy_mode_pitchbend_range(&mut self, semitones: u8) -> Result<(), MpeError> {
        LegacyMode::check_range(semitones)?;
        if let Some(legacy) = &mut self.legacy {
            legacy.pitchbend_range = semitones;
            self.rescale_pitchbends();
            self.report_layout();
        }
        Ok(())
    }

    /// True when notes can play on `channel`: a zone's member channel, or in legacy mode a
    /// channel of its range.
    /// ```
    /// assert!(!syrp_mpe::MpeInstrument::new().is_member_channel(2));
    /// ```
    #[doc(alias = "isMemberChannel")]
    #[must_use]
    pub fn is_member_channel(&self, channel: u8) -> bool {
        matches!(self.role(channel), Role::Member(_) | Role::Legacy)
    }

    /// True when `channel` is an active zone's master channel. Always false in legacy mode.
    /// ```
    /// assert!(!syrp_mpe::MpeInstrument::new().is_master_channel(1));
    /// ```
    #[doc(alias = "isMasterChannel")]
    #[must_use]
    pub fn is_master_channel(&self, channel: u8) -> bool {
        matches!(self.role(channel), Role::Master(_))
    }

    /// True when `channel` is a master or member channel, or in legacy mode in its range.
    /// ```
    /// assert!(!syrp_mpe::MpeInstrument::new().is_using_channel(1));
    /// ```
    #[doc(alias = "isUsingChannel")]
    #[must_use]
    pub fn is_using_channel(&self, channel: u8) -> bool {
        self.role(channel) != Role::Unused
    }

    /// Ends every playing note.
    /// ```
    /// use syrp_mpe::{MpeInstrument, MpeValue};
    /// let mut instrument = MpeInstrument::new();
    /// instrument.set_legacy_mode_enabled(1..=16, 2)?;
    /// instrument.note_on(1, 60, MpeValue::max_value())?;
    /// instrument.release_all_notes();
    /// assert_eq!(instrument.num_playing_notes(), 0);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "releaseAllNotes")]
    pub fn release_all_notes(&mut self) {
        while !self.notes.is_empty() {
            self.release(0);
        }
    }

    /// How many notes are sounding, those held by a pedal included.
    /// ```
    /// assert_eq!(syrp_mpe::MpeInstrument::new().num_playing_notes(), 0);
    /// ```
    #[doc(alias = "getNumPlayingNotes")]
    #[must_use]
    pub fn num_playing_notes(&self) -> usize {
        self.notes.len()
    }

    /// The sounding notes, oldest first.
    /// ```
    /// assert_eq!(syrp_mpe::MpeInstrument::new().notes().count(), 0);
    /// ```
    pub fn notes(&self) -> impl DoubleEndedIterator<Item = MpeNote> + ExactSizeIterator {
        self.notes.iter().map(|entry| entry.note)
    }

    /// The note at `index`, below [`num_playing_notes`](Self::num_playing_notes), oldest first.
    /// ```
    /// assert_eq!(syrp_mpe::MpeInstrument::new().note(0), None);
    /// ```
    #[doc(alias = "getNote")]
    #[must_use]
    pub fn note(&self, index: usize) -> Option<MpeNote> {
        self.notes.get(index).map(|entry| entry.note)
    }

    /// Registers a listener. Allocates, so not for the audio thread.
    /// ```
    /// # struct L; impl syrp_mpe::MpeInstrumentListener for L {}
    /// syrp_mpe::MpeInstrument::new().add_listener(std::sync::Arc::new(L));
    /// ```
    #[doc(alias = "addListener")]
    pub fn add_listener(&mut self, listener: Arc<dyn MpeInstrumentListener>) {
        self.listeners.push(listener);
    }

    /// Removes a listener added earlier (compared by pointer). Returns whether it was found.
    /// ```
    /// # use syrp_mpe::{MpeInstrument, MpeInstrumentListener};
    /// # struct L; impl MpeInstrumentListener for L {}
    /// let listener: std::sync::Arc<dyn MpeInstrumentListener> = std::sync::Arc::new(L);
    /// assert!(!MpeInstrument::new().remove_listener(&listener));
    /// ```
    #[doc(alias = "removeListener")]
    pub fn remove_listener(&mut self, listener: &Arc<dyn MpeInstrumentListener>) -> bool {
        let before = self.listeners.len();
        self.listeners.retain(|l| !Arc::ptr_eq(l, listener));
        self.listeners.len() != before
    }

    fn zone(&self, kind: MpeZoneKind) -> MpeZone {
        match kind {
            MpeZoneKind::Lower => self.layout.lower_zone(),
            MpeZoneKind::Upper => self.layout.upper_zone(),
        }
    }

    fn role(&self, channel: u8) -> Role {
        if let Some(legacy) = self.legacy {
            return if (legacy.first..=legacy.last).contains(&channel) {
                Role::Legacy
            } else {
                Role::Unused
            };
        }
        match self.layout.zone_using(channel) {
            None => Role::Unused,
            Some(zone) if zone.is_member_channel(channel) => Role::Member(zone.kind()),
            Some(zone) => Role::Master(zone.kind()),
        }
    }

    /// The channel whose pedals and mode messages reach notes on `channel`, or `None` when
    /// notes cannot play there.
    fn control_channel(&self, channel: u8) -> Option<u8> {
        match self.role(channel) {
            Role::Member(kind) => Some(self.zone(kind).master_channel()),
            Role::Legacy => Some(channel),
            Role::Master(_) | Role::Unused => None,
        }
    }

    fn total_pitchbend(&self, note: &MpeNote) -> f64 {
        let scaled =
            |value: MpeValue, range: u8| f64::from(value.as_signed_float()) * f64::from(range);
        match (self.role(note.channel), self.legacy) {
            (Role::Member(kind), _) => {
                let zone = self.zone(kind);
                let master = self.channels[usize::from(zone.master_channel() - 1)];
                scaled(note.pitchbend, zone.per_note_pitchbend_range())
                    + scaled(master.pitchbend, zone.master_pitchbend_range())
            }
            (_, Some(legacy)) => scaled(note.pitchbend, legacy.pitchbend_range),
            _ => 0.0,
        }
    }

    /// An id no playing note has. The table is far smaller than the id space, so this ends.
    fn next_id(&mut self) -> u16 {
        loop {
            self.last_id = self.last_id.wrapping_add(1);
            if self.notes().all(|note| note.note_id != self.last_id) {
                return self.last_id;
            }
        }
    }

    /// The index of the note with this channel and key. There is at most one.
    fn position(&self, channel: u8, note: u8) -> Option<usize> {
        self.notes
            .iter()
            .position(|e| e.note.channel == channel && e.note.initial_note == note)
    }

    /// Edits note `i`, updates its total pitch bend and reports it if anything changed.
    fn change(&mut self, i: usize, event: Event, edit: impl FnOnce(&mut MpeNote)) {
        let before = self.notes[i].note;
        let mut note = before;
        edit(&mut note);
        note.total_pitchbend_semitones = self.total_pitchbend(&note);
        if note != before {
            self.notes[i].note = note;
            self.report(event, &note);
        }
    }

    /// Runs `f` on each note whose pedals and mode messages arrive on `channel`. `f` may
    /// remove the note it is given.
    fn for_controlled_notes(&mut self, channel: u8, mut f: impl FnMut(&mut Self, usize)) {
        let mut i = 0;
        while i < self.notes.len() {
            let before = self.notes.len();
            if self.control_channel(self.notes[i].note.channel) == Some(channel) {
                f(self, i);
            }
            if self.notes.len() == before {
                i += 1;
            }
        }
    }

    fn rescale_pitchbends(&mut self) {
        for i in 0..self.notes.len() {
            self.change(i, Event::Pitchbend, |_| {});
        }
    }

    fn key_up(&mut self, i: usize, velocity: MpeValue) {
        if self.notes[i].note.key_state.is_key_down() {
            self.notes[i].note.note_off_velocity = velocity;
            self.update_key_state(i, false);
        }
    }

    /// Sets note `i`'s key state from its key and pedals, and ends it if nothing holds it.
    fn update_key_state(&mut self, i: usize, key_down: bool) {
        let entry = self.notes[i];
        let state = MpeKeyState::from_parts(key_down, entry.sustain || entry.sostenuto);
        if state == MpeKeyState::Off {
            self.release(i);
        } else {
            self.change(i, Event::KeyState, |note| note.key_state = state);
        }
    }

    fn release(&mut self, i: usize) {
        let mut note = self.notes.remove(i).note;
        note.key_state = MpeKeyState::Off;
        self.report(Event::Released, &note);
    }

    /// Lets the layout read a controller message and follows what it changed.
    fn follow_layout(&mut self, message: &impl MidiData) {
        if self.legacy.is_some() {
            return;
        }
        let before = (self.layout.lower_zone(), self.layout.upper_zone());
        let roles: [Role; 16] = std::array::from_fn(|c| self.role(c as u8 + 1));
        self.layout.process_next_midi_event(message);
        if (self.layout.lower_zone(), self.layout.upper_zone()) == before {
            return;
        }
        let changed = |this: &Self, c: usize| this.role(c as u8 + 1) != roles[c];
        let mut i = 0;
        while i < self.notes.len() {
            if changed(self, usize::from(self.notes[i].note.channel - 1)) {
                self.release(i);
            } else {
                i += 1;
            }
        }
        for c in 0..16 {
            if changed(self, c) {
                self.channels[c] = IDLE;
            }
        }
        self.rescale_pitchbends();
        self.report_layout();
    }

    /// Ends every note and forgets every channel's values.
    fn reset(&mut self) {
        self.release_all_notes();
        self.channels = [IDLE; 16];
    }

    fn report_layout(&self) {
        for listener in &self.listeners {
            listener.zone_layout_changed();
        }
    }
}
