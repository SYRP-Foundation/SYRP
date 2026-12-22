// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Tests for work/specs/WP-2.1-06.md, B3 (pitch bend, pressure and timbre of
//! `MpeInstrument`) and B6 (a stream from the MPE specification).

use std::sync::{Arc, Mutex};

use syrp_midi::MidiMessage;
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
    fn note_pressure_changed(&self, note: &MpeNote) {
        self.push("pressure", note);
    }
    fn note_pitchbend_changed(&self, note: &MpeNote) {
        self.push("pitchbend", note);
    }
    fn note_timbre_changed(&self, note: &MpeNote) {
        self.push("timbre", note);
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

#[test]
fn b3_a_new_note_starts_from_its_channels_last_values() {
    let (mut mpe, log) = instrument(15, 0);
    feed(&mut mpe, &[&[0xE1, 0, 0], &[0xD1, 33], &[0xB1, 74, 100]]);
    assert!(log.take().is_empty());
    feed(&mut mpe, &[&[0x91, 60, 90], &[0x92, 61, 90]]);
    let note = mpe.note(0).unwrap();
    assert_eq!(note.pitchbend(), MpeValue::min_value());
    assert_eq!(note.total_pitchbend_semitones(), -48.0);
    assert_eq!((note.pressure(), note.timbre()), (v7(33), v7(100)));
    assert_eq!(note.initial_timbre(), v7(100));
    let untouched = mpe.note(1).unwrap();
    assert_eq!(untouched.total_pitchbend_semitones(), 0.0);
    assert_eq!(untouched.pressure(), MpeValue::min_value());
    assert_eq!(untouched.timbre(), MpeValue::centre_value());
}

#[test]
fn b3_expression_changes_one_note_and_reports_real_changes_only() {
    let (mut mpe, log) = instrument(15, 0);
    feed(&mut mpe, &[&[0x91, 60, 90], &[0x92, 64, 90]]);
    log.take();
    let messages: [&[u8]; 3] = [&[0xE2, 127, 127], &[0xD2, 99], &[0xB2, 74, 5]];
    feed(&mut mpe, &messages);
    feed(&mut mpe, &messages);
    assert_eq!(
        log.take(),
        [("pitchbend", 64), ("pressure", 64), ("timbre", 64)]
    );
    let note = mpe.note(1).unwrap();
    assert_eq!(note.total_pitchbend_semitones(), 48.0);
    assert_eq!((note.pressure(), note.timbre()), (v7(99), v7(5)));
    assert_eq!(note.initial_timbre(), MpeValue::centre_value());
    mpe.poly_pressure(2, 60, v7(7)).unwrap();
    mpe.poly_pressure(2, 61, v7(7)).unwrap();
    assert_eq!(log.take(), [("pressure", 60)]);
}

#[test]
fn b3_master_messages_reach_every_note_of_their_zone_only() {
    let (mut mpe, log) = instrument(5, 5);
    feed(
        &mut mpe,
        &[&[0x91, 60, 90], &[0x92, 62, 90], &[0x9E, 72, 90]],
    );
    feed(&mut mpe, &[&[0xE1, 127, 127]]);
    log.take();
    feed(&mut mpe, &[&[0xE0, 127, 127]]);
    assert_eq!(log.take(), [("pitchbend", 60), ("pitchbend", 62)]);
    let totals: Vec<f64> = mpe.notes().map(|n| n.total_pitchbend_semitones()).collect();
    assert_eq!(totals, [50.0, 2.0, 0.0]);
    feed(&mut mpe, &[&[0xD0, 80], &[0xBF, 74, 9]]);
    assert_eq!(
        log.take(),
        [("pressure", 60), ("pressure", 62), ("timbre", 72)]
    );
    // The master bend also applies to notes that start later.
    feed(&mut mpe, &[&[0x93, 65, 90]]);
    assert_eq!(mpe.note(3).unwrap().total_pitchbend_semitones(), 2.0);
}

#[test]
fn b3_a_new_pitchbend_range_rescales_playing_notes() {
    let (mut mpe, log) = instrument(15, 0);
    feed(
        &mut mpe,
        &[&[0xE1, 127, 127], &[0x91, 60, 90], &[0x92, 61, 90]],
    );
    log.take();
    feed(
        &mut mpe,
        &[&[0xB4, 101, 0], &[0xB4, 100, 0], &[0xB4, 6, 24]],
    );
    assert_eq!(log.take(), [("pitchbend", 60), ("layout", 0)]);
    assert_eq!(mpe.note(0).unwrap().total_pitchbend_semitones(), 24.0);
}

#[test]
fn b6_the_specifications_note_on_example_sets_the_initial_expression() {
    // Zone set-up by an MPE Configuration Message, then the specification's example: pitch
    // bend, timbre and zero pressure on channel 3, then the note on.
    let mut mpe = MpeInstrument::new();
    feed(
        &mut mpe,
        &[&[0xB0, 100, 6], &[0xB0, 101, 0], &[0xB0, 6, 15]],
    );
    let steps: [&[u8]; 3] = [&[0xE2, 0x2B, 0x41], &[0xB2, 0x4A, 0x40], &[0xD2, 0]];
    for step in steps {
        feed(&mut mpe, &[step]);
        assert_eq!(mpe.num_playing_notes(), 0);
    }
    feed(&mut mpe, &[&[0x92, 0x3C, 0x38]]);
    let note = mpe.note(0).unwrap();
    assert_eq!((note.channel(), note.initial_note()), (3, 60));
    assert_eq!(note.note_on_velocity().as_7bit(), 0x38);
    assert_eq!(note.pitchbend().as_14bit(), 0x41 * 128 + 0x2B);
    let expected = 171.0 / 8191.0 * 48.0;
    assert!((note.total_pitchbend_semitones() - expected).abs() < 1e-5);
    assert_eq!(note.initial_timbre(), MpeValue::centre_value());
    assert_eq!(note.pressure(), MpeValue::min_value());
    // The pressure rises, the whole zone bends down, then the key is lifted.
    feed(&mut mpe, &[&[0xD2, 100]]);
    assert_eq!(mpe.note(0).unwrap().pressure().as_7bit(), 100);
    feed(&mut mpe, &[&[0xE0, 0, 0]]);
    let bent = mpe.note(0).unwrap().total_pitchbend_semitones();
    assert!((bent - (expected - 2.0)).abs() < 1e-5);
    feed(&mut mpe, &[&[0x82, 0x3C, 0x40]]);
    assert_eq!(mpe.num_playing_notes(), 0);
}

#[test]
fn b3_a_new_layout_forgets_expression() {
    let (mut mpe, _) = instrument(15, 0);
    feed(&mut mpe, &[&[0xE1, 0, 0], &[0xE0, 0, 0], &[0xD1, 9]]);
    let layout = mpe.zone_layout().clone();
    mpe.set_zone_layout(&layout);
    feed(&mut mpe, &[&[0x91, 60, 90]]);
    let note = mpe.note(0).unwrap();
    assert_eq!(note.total_pitchbend_semitones(), 0.0);
    assert_eq!(note.pressure(), MpeValue::min_value());
}

#[test]
fn b3_legacy_mode_bends_each_channel_by_its_own_range() {
    let mut mpe = MpeInstrument::new();
    mpe.set_legacy_mode_enabled(1..=3, 2).unwrap();
    feed(
        &mut mpe,
        &[&[0x90, 50, 90], &[0x91, 51, 90], &[0xE0, 127, 127]],
    );
    let totals = |mpe: &MpeInstrument| -> Vec<f64> {
        mpe.notes().map(|n| n.total_pitchbend_semitones()).collect()
    };
    assert_eq!(totals(&mpe), [2.0, 0.0]);
    mpe.set_legacy_mode_pitchbend_range(12).unwrap();
    assert_eq!(totals(&mpe), [12.0, 0.0]);
}

#[test]
fn b3_expression_refuses_bad_channels_and_notes() {
    let (mut mpe, _) = instrument(15, 0);
    let bad = Err(MpeError::ValueOutOfRange);
    let v = v7(1);
    for channel in [0, 17] {
        assert_eq!(mpe.poly_pressure(channel, 60, v), bad);
        assert_eq!(mpe.pitchbend(channel, v), bad);
        assert_eq!(mpe.pressure(channel, v), bad);
        assert_eq!(mpe.timbre(channel, v), bad);
    }
    assert_eq!(mpe.poly_pressure(2, 128, v), bad);
}

#[test]
fn b3_expression_and_pedals_never_allocate() {
    let mut layout = MpeZoneLayout::new();
    layout.set_lower_zone(15, 48, 2).unwrap();
    let mut mpe = MpeInstrument::with_capacity(4).unwrap(); // no log: it allocates
    mpe.set_zone_layout(&layout);
    let stream: Vec<MidiMessage> = [
        &[0x91u8, 60, 90][..],
        &[0x92, 61, 90],
        &[0xE1, 1, 2],
        &[0xE0, 1, 2],
        &[0xD1, 5],
        &[0xB1, 74, 5],
        &[0xA1, 60, 3],
        &[0xB0, 64, 127],
        &[0xB0, 66, 127],
        &[0x81, 60, 0],
        &[0xB0, 64, 0],
        &[0xB0, 66, 0],
    ]
    .iter()
    .map(|bytes| MidiMessage::from_bytes(bytes).unwrap())
    .collect();
    syrp_rt::no_alloc(|| {
        for message in &stream {
            mpe.process_next_midi_event(message).unwrap();
        }
    });
    assert_eq!(mpe.num_playing_notes(), 1);
}
