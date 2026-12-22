// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Tests for work/specs/WP-2.1-06.md, B3: pedals, tracking modes, mode messages and note
//! lookups of `MpeInstrument`, and its state under random streams.

use std::sync::{Arc, Mutex};

use proptest::prelude::*;
use syrp_midi::MidiMessage;
use syrp_mpe::{
    MpeInstrument, MpeInstrumentListener, MpeKeyState, MpeNote, MpeTrackingMode, MpeValue,
    MpeZoneLayout,
};

use MpeKeyState::{KeyDown, KeyDownAndSustained, Off, Sustained};

/// Follows the notes through the callbacks alone: the newest copy of each sounding note, and
/// the key states reported.
#[derive(Default)]
struct Mirror(Mutex<(Vec<MpeNote>, KeyStates)>);

/// Reported key states, each with its key number.
type KeyStates = Vec<(u8, MpeKeyState)>;

impl Mirror {
    fn update(&self, note: &MpeNote) {
        let notes = &mut self.0.lock().unwrap().0;
        let old = notes.iter_mut().find(|n| n.note_id() == note.note_id());
        let old = old.expect("a change to a note that was never added");
        assert_ne!(old, note, "a report without a change");
        *old = *note;
    }
    fn key_states(&self) -> KeyStates {
        std::mem::take(&mut self.0.lock().unwrap().1)
    }
}

impl MpeInstrumentListener for Mirror {
    fn note_added(&self, note: &MpeNote) {
        let notes = &mut self.0.lock().unwrap().0;
        assert!(notes.iter().all(|n| n.note_id() != note.note_id()));
        notes.push(*note);
    }
    fn note_pressure_changed(&self, note: &MpeNote) {
        self.update(note);
    }
    fn note_pitchbend_changed(&self, note: &MpeNote) {
        self.update(note);
    }
    fn note_timbre_changed(&self, note: &MpeNote) {
        self.update(note);
    }
    fn note_key_state_changed(&self, note: &MpeNote) {
        self.update(note);
        let state = (note.initial_note(), note.key_state());
        self.0.lock().unwrap().1.push(state);
    }
    fn note_released(&self, note: &MpeNote) {
        let mut inner = self.0.lock().unwrap();
        let before = inner.0.len();
        inner.0.retain(|n| n.note_id() != note.note_id());
        assert_eq!(inner.0.len() + 1, before);
        inner.1.push((note.initial_note(), note.key_state()));
    }
}

fn instrument(lower: u8, upper: u8) -> (MpeInstrument, Arc<Mirror>) {
    let mut layout = MpeZoneLayout::new();
    layout.set_lower_zone(lower, 48, 2).unwrap();
    layout.set_upper_zone(upper, 48, 2).unwrap();
    let mut mpe = MpeInstrument::new();
    mpe.set_zone_layout(&layout);
    let mirror = Arc::new(Mirror::default());
    mpe.add_listener(mirror.clone());
    (mpe, mirror)
}

fn feed(mpe: &mut MpeInstrument, messages: &[[u8; 3]]) {
    for bytes in messages {
        let message = MidiMessage::from_bytes(bytes).unwrap();
        mpe.process_next_midi_event(&message).unwrap();
    }
}

fn states(mpe: &MpeInstrument) -> KeyStates {
    mpe.notes()
        .map(|n| (n.initial_note(), n.key_state()))
        .collect()
}

#[test]
fn b3_sustain_holds_the_zones_notes_until_the_pedal_lifts() {
    let (mut mpe, mirror) = instrument(5, 5);
    feed(&mut mpe, &[[0x91, 60, 90], [0x9E, 72, 90], [0xB0, 64, 127]]);
    assert_eq!(mirror.key_states(), [(60, KeyDownAndSustained)]);
    feed(&mut mpe, &[[0x92, 62, 90], [0x81, 60, 0], [0x8E, 72, 0]]);
    assert_eq!(states(&mpe), [(60, Sustained), (62, KeyDownAndSustained)]);
    mirror.key_states();
    feed(&mut mpe, &[[0xB0, 64, 63]]); // below 64 is up
    assert_eq!(mirror.key_states(), [(60, Off), (62, KeyDown)]);
    assert_eq!(states(&mpe), [(62, KeyDown)]);
}

#[test]
fn b3_pedals_on_member_channels_do_nothing() {
    let (mut mpe, _) = instrument(5, 0);
    feed(
        &mut mpe,
        &[[0x91, 60, 90], [0xB1, 64, 127], [0xB1, 66, 127]],
    );
    assert_eq!(states(&mpe), [(60, KeyDown)]);
    assert!(mpe.sustain_pedal(0, true).is_err() && mpe.sostenuto_pedal(17, true).is_err());
}

#[test]
fn b3_sostenuto_holds_only_the_keys_down_when_it_was_pressed() {
    let (mut mpe, _) = instrument(5, 0);
    feed(&mut mpe, &[[0x91, 60, 90], [0xB0, 66, 127], [0x92, 62, 90]]);
    assert_eq!(states(&mpe), [(60, KeyDownAndSustained), (62, KeyDown)]);
    feed(&mut mpe, &[[0xB0, 66, 100]]); // still down: catches nothing new
    feed(&mut mpe, &[[0x81, 60, 0], [0x82, 62, 0]]);
    assert_eq!(states(&mpe), [(60, Sustained)]);
    // Either pedal is enough to hold the note.
    feed(&mut mpe, &[[0xB0, 64, 127], [0xB0, 66, 0]]);
    assert_eq!(states(&mpe), [(60, Sustained)]);
    feed(&mut mpe, &[[0xB0, 64, 0]]);
    assert_eq!(states(&mpe), []);
}

#[test]
fn b3_legacy_pedals_act_on_their_own_channel_syrp_choice() {
    let mut mpe = MpeInstrument::new();
    mpe.set_legacy_mode_enabled(1..=16, 2).unwrap();
    feed(&mut mpe, &[[0xB1, 64, 127], [0x90, 60, 90], [0x91, 62, 90]]);
    assert_eq!(states(&mpe), [(60, KeyDown), (62, KeyDownAndSustained)]);
}

#[test]
fn b3_mode_messages_silence_a_zone_from_its_master_channel() {
    let (mut mpe, _) = instrument(5, 5);
    let play = [[0x91, 60, 90], [0x92, 62, 90], [0x9E, 72, 90]];
    feed(&mut mpe, &play);
    feed(&mut mpe, &[[0xB1, 120, 0], [0xB1, 123, 0]]); // a member channel: ignored
    assert_eq!(mpe.num_playing_notes(), 3);
    feed(&mut mpe, &[[0xB0, 64, 127], [0xB0, 123, 0]]);
    assert_eq!(
        states(&mpe),
        [(60, Sustained), (62, Sustained), (72, KeyDown)]
    );
    feed(&mut mpe, &[[0xB0, 120, 0]]);
    assert_eq!(states(&mpe), [(72, KeyDown)]);
}

#[test]
fn b3_tracking_modes_pick_notes_on_a_shared_channel() {
    // Keys 64 and 60 are down, 50 and 70 are only sustained; 70 is the newest.
    let cases = [
        (MpeTrackingMode::LastNotePlayed, vec![70]),
        (MpeTrackingMode::LowestNote, vec![60]),
        (MpeTrackingMode::HighestNote, vec![64]),
        (MpeTrackingMode::AllNotes, vec![50, 64, 60, 70]),
    ];
    for (mode, expected) in cases {
        for dimension in 0..3 {
            let (mut mpe, _) = instrument(5, 0);
            match dimension {
                0 => mpe.set_pressure_tracking_mode(mode),
                1 => mpe.set_pitchbend_tracking_mode(mode),
                _ => mpe.set_timbre_tracking_mode(mode),
            }
            for key in [50, 64, 60, 70] {
                feed(&mut mpe, &[[0x91, key, 90]]);
            }
            feed(&mut mpe, &[[0xB0, 64, 127], [0x81, 50, 0], [0x81, 70, 0]]);
            let v = MpeValue::max_value();
            let changed: fn(&MpeNote) -> MpeValue = match dimension {
                0 => {
                    mpe.pressure(2, v).unwrap();
                    |n| n.pressure()
                }
                1 => {
                    mpe.pitchbend(2, v).unwrap();
                    |n| n.pitchbend()
                }
                _ => {
                    mpe.timbre(2, v).unwrap();
                    |n| n.timbre()
                }
            };
            let hit: Vec<u8> = mpe
                .notes()
                .filter(|n| changed(n) == v)
                .map(|n| n.initial_note())
                .collect();
            assert_eq!(hit, expected, "{mode:?}, dimension {dimension}");
        }
    }
}

#[test]
fn b3_notes_are_found_by_index_id_and_channel() {
    let (mut mpe, _) = instrument(5, 0);
    feed(&mut mpe, &[[0x91, 60, 90], [0x91, 62, 90], [0x92, 64, 90]]);
    let [a, b, c] = [0, 1, 2].map(|i| mpe.note(i).unwrap());
    assert_eq!(mpe.note(3), None);
    assert_eq!(mpe.note_with_id(b.note_id()), Some(b));
    assert_eq!(mpe.note_with_id(0), None);
    assert_eq!(mpe.note_on_channel(2, 60), Some(a));
    assert_eq!(mpe.note_on_channel(3, 60), None);
    assert_eq!(mpe.most_recent_note(2), Some(b));
    assert_eq!(mpe.most_recent_note(4), None);
    assert_eq!(mpe.most_recent_note_other_than(&c), Some(b));
    assert_eq!(mpe.most_recent_note_other_than(&a), Some(c));
    // A sustained note sounds but no longer counts as the channel's most recent.
    feed(&mut mpe, &[[0xB0, 64, 127], [0x81, 62, 0]]);
    assert_eq!(mpe.most_recent_note(2).unwrap().note_id(), a.note_id());
}

/// Bytes of a random message: mostly the ones the instrument follows.
fn message() -> impl Strategy<Value = Vec<u8>> {
    let control = prop::sample::select(vec![6u8, 38, 64, 66, 74, 100, 101, 120, 123]);
    let value = prop_oneof![0u8..16, any::<u8>().prop_map(|v| v & 127)];
    prop_oneof![
        6 => (0u8..16, 58u8..64, 0u8..128).prop_map(|(c, n, v)| vec![0x90 | c, n, v]),
        3 => (0u8..16, 58u8..64, 0u8..128).prop_map(|(c, n, v)| vec![0x80 | c, n, v]),
        2 => (0u8..16, 0u8..128, 0u8..128).prop_map(|(c, l, m)| vec![0xE0 | c, l, m]),
        2 => (0u8..16, 0u8..128).prop_map(|(c, v)| vec![0xD0 | c, v]),
        6 => (prop_oneof![Just(0u8), Just(15), 0u8..16], control, value)
            .prop_map(|(c, n, v)| vec![0xB0 | c, n, v]),
    ]
}

proptest! {
    // A proptest macro block: it generates and shrinks the streams.
    #[test]
    fn b3_listeners_and_lookups_agree_under_random_streams(
        stream in prop::collection::vec(message(), 1..120),
        legacy in any::<bool>(),
    ) {
        let (mut mpe, mirror) = instrument(7, 7);
        if legacy {
            mpe.set_legacy_mode_enabled(1..=12, 2).unwrap();
        }
        for bytes in stream {
            mpe.process_next_midi_event(&MidiMessage::from_bytes(&bytes).unwrap()).unwrap();
            let notes: Vec<MpeNote> = mpe.notes().collect();
            prop_assert_eq!(&notes, &mirror.0.lock().unwrap().0);
            for note in &notes {
                prop_assert!(mpe.is_member_channel(note.channel()));
                prop_assert_ne!(note.key_state(), Off);
                prop_assert_eq!(mpe.note_with_id(note.note_id()), Some(*note));
                prop_assert_eq!(mpe.note_on_channel(note.channel(), note.initial_note()), Some(*note));
            }
        }
        mpe.release_all_notes();
        prop_assert!(mirror.0.lock().unwrap().0.is_empty());
    }
}
