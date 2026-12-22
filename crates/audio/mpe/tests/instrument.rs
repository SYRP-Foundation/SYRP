// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Tests for work/specs/WP-2.1-06.md, B3: notes, layouts and legacy mode of
//! `MpeInstrument`.

use std::sync::{Arc, Mutex};

use syrp_midi::MidiMessage;
use syrp_mpe::instrument::{DEFAULT_NOTE_CAPACITY, MAX_NOTE_CAPACITY};
use syrp_mpe::{
    MpeError, MpeInstrument, MpeInstrumentListener, MpeKeyState, MpeNote, MpeValue, MpeZoneLayout,
};

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

/// Records every callback as its name and the note's key number (0 for the layout).
#[derive(Default)]
struct Log(Mutex<Vec<(&'static str, u8)>>);

impl Log {
    fn push(&self, what: &'static str, note: &MpeNote) {
        self.0.lock().unwrap().push((what, note.initial_note()));
    }
    fn take(&self) -> Vec<(&'static str, u8)> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

impl MpeInstrumentListener for Log {
    fn note_added(&self, note: &MpeNote) {
        self.push("added", note);
    }
    fn note_released(&self, note: &MpeNote) {
        assert_eq!(note.key_state(), MpeKeyState::Off);
        self.push("released", note);
    }
    fn zone_layout_changed(&self) {
        self.0.lock().unwrap().push(("layout", 0));
    }
}

/// An instrument with the given zones (48 and 2 semitones) and a log.
fn instrument(lower: u8, upper: u8) -> (MpeInstrument, Arc<Log>) {
    let mut layout = MpeZoneLayout::new();
    layout.set_lower_zone(lower, 48, 2).unwrap();
    layout.set_upper_zone(upper, 48, 2).unwrap();
    let mut instrument = MpeInstrument::new();
    instrument.set_zone_layout(&layout);
    let log = Arc::new(Log::default());
    instrument.add_listener(log.clone());
    (instrument, log)
}

fn feed(instrument: &mut MpeInstrument, messages: &[&[u8]]) {
    for bytes in messages {
        let message = MidiMessage::from_bytes(bytes).unwrap();
        instrument.process_next_midi_event(&message).unwrap();
    }
}

fn v7(value: u8) -> MpeValue {
    MpeValue::from_7bit(value).unwrap()
}

fn keys(instrument: &MpeInstrument) -> Vec<u8> {
    instrument.notes().map(|n| n.initial_note()).collect()
}

#[test]
fn b3_notes_play_on_member_channels_only() {
    let (mut mpe, log) = instrument(3, 2);
    for channel in 1..=16 {
        mpe.note_on(channel, 40 + channel, v7(100)).unwrap();
    }
    assert_eq!(keys(&mpe), [42, 43, 44, 54, 55]);
    assert_eq!(log.take().len(), 5);
    for channel in 0..=17 {
        let member = [2, 3, 4, 14, 15].contains(&channel);
        let master = [1, 16].contains(&channel);
        assert_eq!(mpe.is_member_channel(channel), member);
        assert_eq!(mpe.is_master_channel(channel), master);
        assert_eq!(mpe.is_using_channel(channel), member || master);
    }
    assert!(MpeInstrument::new().notes().next().is_none());
}

#[test]
fn b3_note_off_ends_the_note_with_its_release_velocity() {
    let (mut mpe, _) = instrument(15, 0);
    struct Lift;
    impl MpeInstrumentListener for Lift {
        fn note_released(&self, note: &MpeNote) {
            assert_eq!(note.note_off_velocity().as_7bit(), 30 + note.initial_note());
        }
    }
    mpe.add_listener(Arc::new(Lift));
    // Note 34 ends with a note on of velocity 0, which means release velocity 64.
    feed(&mut mpe, &[&[0x91, 20, 90], &[0x92, 34, 90]]);
    feed(&mut mpe, &[&[0x82, 20, 50]]); // the wrong channel
    assert_eq!(keys(&mpe), [20, 34]);
    feed(&mut mpe, &[&[0x81, 20, 50], &[0x92, 34, 0]]);
    assert_eq!(mpe.num_playing_notes(), 0);
}

#[test]
fn b3_a_repeated_key_on_a_channel_replaces_the_old_note() {
    let (mut mpe, log) = instrument(15, 0);
    feed(&mut mpe, &[&[0x91, 60, 90], &[0x91, 60, 40]]);
    assert_eq!(mpe.num_playing_notes(), 1);
    assert_eq!(mpe.note(0).unwrap().note_on_velocity(), v7(40));
    assert_eq!(log.take(), [("added", 60), ("released", 60), ("added", 60)]);
    feed(&mut mpe, &[&[0x92, 60, 90]]); // the same key on another channel is another note
    let ids: Vec<u16> = mpe.notes().map(|n| n.note_id()).collect();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
}

#[test]
fn b3_setting_a_layout_ends_every_note() {
    let (mut mpe, log) = instrument(15, 0);
    feed(&mut mpe, &[&[0x91, 60, 90], &[0x92, 61, 90]]);
    log.take();
    let layout = mpe.zone_layout().clone();
    mpe.set_zone_layout(&layout);
    assert_eq!(
        log.take(),
        [("released", 60), ("released", 61), ("layout", 0)]
    );
}

#[test]
fn b3_configuration_messages_end_notes_on_channels_that_change_zone() {
    let (mut mpe, log) = instrument(10, 4);
    feed(
        &mut mpe,
        &[&[0x91, 60, 90], &[0x99, 61, 90], &[0x9E, 62, 90]],
    );
    log.take();
    // The upper zone grows to 8 channels (8 to 15) and takes channels 8 to 11.
    feed(&mut mpe, &[&[0xBF, 101, 0], &[0xBF, 100, 6], &[0xBF, 6, 8]]);
    assert_eq!(log.take(), [("released", 61), ("layout", 0)]);
    assert_eq!(mpe.zone_layout().lower_zone().member_channel_count(), 6);
    assert_eq!(keys(&mpe), [60, 62]);
}

#[test]
fn b3_mode_messages_end_a_zones_notes_from_its_master_channel() {
    for controller in [120, 123] {
        let (mut mpe, _) = instrument(5, 5);
        feed(
            &mut mpe,
            &[&[0x91, 60, 90], &[0x92, 62, 90], &[0x9E, 72, 90]],
        );
        feed(&mut mpe, &[&[0xB1, controller, 0]]); // a member channel: ignored
        assert_eq!(mpe.num_playing_notes(), 3);
        feed(&mut mpe, &[&[0xB0, controller, 0]]);
        assert_eq!(keys(&mpe), [72]);
    }
}

#[test]
fn b3_legacy_mode_uses_its_channel_range_and_pitchbend_range() {
    let (mut mpe, log) = instrument(15, 0);
    feed(&mut mpe, &[&[0x91, 60, 90]]);
    log.take();
    mpe.set_legacy_mode_enabled(1..=3, 2).unwrap();
    assert_eq!(log.take(), [("released", 60), ("layout", 0)]);
    mpe.set_legacy_mode_enabled(5..=6, 7).unwrap(); // already on: nothing happens
    assert_eq!(mpe.legacy_mode(), Some((1..=3, 2)));
    feed(&mut mpe, &[&[0x90, 50, 90], &[0x93, 51, 90]]);
    assert_eq!(keys(&mpe), [50]);
    assert!(!mpe.is_master_channel(1) && mpe.is_using_channel(1));
    // RPNs change nothing in legacy mode.
    feed(&mut mpe, &[&[0xB0, 101, 0], &[0xB0, 100, 6], &[0xB0, 6, 3]]);
    assert_eq!(mpe.zone_layout().lower_zone().member_channel_count(), 15);
    mpe.set_legacy_mode_pitchbend_range(12).unwrap();
    assert_eq!(mpe.legacy_mode(), Some((1..=3, 12)));
    assert_eq!(keys(&mpe), [50]);
    mpe.set_legacy_mode_channel_range(4..=4).unwrap();
    assert_eq!(mpe.num_playing_notes(), 0);
    assert_eq!(mpe.legacy_mode(), Some((4..=4, 12)));
    mpe.set_zone_layout(&MpeZoneLayout::new());
    assert_eq!(mpe.legacy_mode(), None);
    mpe.set_legacy_mode_channel_range(1..=2).unwrap(); // off: nothing happens
    mpe.set_legacy_mode_pitchbend_range(1).unwrap();
    assert_eq!(mpe.legacy_mode(), None);
}

#[test]
fn b3_bad_arguments_are_refused() {
    let (mut mpe, _) = instrument(15, 0);
    let bad = Err(MpeError::ValueOutOfRange);
    let v = v7(1);
    for channel in [0, 17] {
        assert_eq!(mpe.note_on(channel, 60, v), bad);
        assert_eq!(mpe.note_off(channel, 60, v), bad);
    }
    assert_eq!(mpe.note_on(2, 128, v), bad);
    assert_eq!(mpe.note_off(2, 128, v), bad);
    #[allow(
        clippy::reversed_empty_ranges,
        reason = "the empty range is the case tested"
    )]
    for range in [0..=3, 1..=17, 5..=4] {
        assert_eq!(mpe.set_legacy_mode_enabled(range.clone(), 2), bad);
        assert_eq!(mpe.set_legacy_mode_channel_range(range), bad);
    }
    assert_eq!(mpe.set_legacy_mode_enabled(1..=16, 97), bad);
    assert_eq!(mpe.set_legacy_mode_pitchbend_range(97), bad);
    assert_eq!(mpe.legacy_mode(), None);
}

#[test]
fn b3_a_full_table_drops_the_new_note_and_keeps_the_rest() {
    let mut mpe = MpeInstrument::with_capacity(usize::MAX).unwrap();
    mpe.set_legacy_mode_enabled(1..=16, 2).unwrap();
    for channel in 1..=16 {
        for note in 0..128 {
            mpe.note_on(channel, note, v7(1)).unwrap();
        }
    }
    assert_eq!(mpe.num_playing_notes(), MAX_NOTE_CAPACITY);

    let mut mpe = MpeInstrument::new();
    mpe.set_legacy_mode_enabled(1..=2, 2).unwrap();
    for note in 0..DEFAULT_NOTE_CAPACITY as u8 {
        mpe.note_on(1, note, v7(1)).unwrap();
    }
    assert_eq!(mpe.note_on(2, 0, v7(1)), Err(MpeError::NoteTableFull));
    assert_eq!(mpe.num_playing_notes(), DEFAULT_NOTE_CAPACITY);
    mpe.note_on(1, 5, v7(9)).unwrap(); // replacing a note needs no room
}

#[test]
fn b3_processing_events_never_allocates() {
    let mut mpe = MpeInstrument::with_capacity(20).unwrap();
    let stream: Vec<MidiMessage> = [
        &[0xB0u8, 101, 0][..],
        &[0xB0, 100, 6],
        &[0xB0, 6, 15],
        &[0x91, 60, 90],
        &[0x92, 61, 90],
        &[0x81, 60, 0],
        &[0xB0, 6, 0],
    ]
    .iter()
    .map(|bytes| MidiMessage::from_bytes(bytes).unwrap())
    .collect();
    syrp_rt::no_alloc(|| {
        for message in &stream[..6] {
            mpe.process_next_midi_event(message).unwrap();
        }
        assert_eq!(mpe.num_playing_notes(), 1);
        mpe.process_next_midi_event(&stream[6]).unwrap();
        mpe.set_legacy_mode_enabled(1..=16, 2).unwrap();
        mpe.set_zone_layout(&MpeZoneLayout::new());
    });
    assert_eq!(mpe.num_playing_notes(), 0);
}
