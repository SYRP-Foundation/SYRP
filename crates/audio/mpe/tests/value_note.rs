// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Tests for work/specs/WP-2.1-06.md, B1: `MpeValue` and `MpeNote`, and their error codes.

use proptest::prelude::*;
use syrp_error::Diagnostic;
use syrp_mpe::{MpeError, MpeKeyState, MpeNote, MpeValue};

#[test]
fn b1_minimum_centre_and_maximum_are_exact_at_every_resolution() {
    let cases = [
        (MpeValue::min_value(), 0, 0, -1.0, 0.0),
        (MpeValue::centre_value(), 64, 8192, 0.0, 8192.0 / 16383.0),
        (MpeValue::max_value(), 127, 16383, 1.0, 1.0),
    ];
    for (value, seven, fourteen, signed, unsigned) in cases {
        assert_eq!(MpeValue::from_7bit(seven), Ok(value));
        assert_eq!(MpeValue::from_14bit(fourteen), Ok(value));
        assert_eq!(MpeValue::from_signed_float(signed), Ok(value));
        assert_eq!(MpeValue::from_unsigned_float(unsigned), Ok(value));
        assert_eq!((value.as_7bit(), value.as_14bit()), (seven, fourteen));
        assert_eq!(value.as_signed_float(), signed);
        assert_eq!(value.as_unsigned_float(), unsigned);
    }
    assert_eq!(MpeValue::default(), MpeValue::centre_value());
}

#[test]
fn b1_seven_bit_values_round_trip_and_increase() {
    let wide: Vec<MpeValue> = (0..=127).map(|v| MpeValue::from_7bit(v).unwrap()).collect();
    for (seven, value) in (0u8..).zip(&wide) {
        assert_eq!(value.as_7bit(), seven);
    }
    assert!(wide.windows(2).all(|w| w[0] < w[1]));
}

#[test]
fn b1_out_of_range_integers_and_nan_are_refused_and_floats_clamp() {
    let out_of_range = Err(MpeError::ValueOutOfRange);
    assert_eq!(MpeValue::from_7bit(128), out_of_range);
    assert_eq!(MpeValue::from_7bit(255), out_of_range);
    assert_eq!(MpeValue::from_14bit(16384), out_of_range);
    assert_eq!(MpeValue::from_unsigned_float(f32::NAN), out_of_range);
    assert_eq!(MpeValue::from_signed_float(f32::NAN), out_of_range);
    for make in [MpeValue::from_unsigned_float, MpeValue::from_signed_float] {
        assert_eq!(make(f32::INFINITY), Ok(MpeValue::max_value()));
        assert_eq!(make(f32::NEG_INFINITY), Ok(MpeValue::min_value()));
    }
}

proptest! {
    // A proptest macro block: it generates and shrinks the inputs.
    #[test]
    fn b1_fourteen_bit_values_survive_every_float_round_trip(v in 0u16..=16383) {
        let value = MpeValue::from_14bit(v).unwrap();
        prop_assert_eq!(value.as_14bit(), v);
        prop_assert_eq!(MpeValue::from_unsigned_float(value.as_unsigned_float()), Ok(value));
        prop_assert_eq!(MpeValue::from_signed_float(value.as_signed_float()), Ok(value));
    }
}

#[test]
fn b1_a_new_note_holds_its_documented_defaults() {
    let velocity = MpeValue::from_7bit(100).unwrap();
    let note = MpeNote::new(3, 5, 60, velocity).unwrap();
    assert_eq!(note.note_id(), 3);
    assert_eq!((note.channel(), note.initial_note()), (5, 60));
    assert_eq!(note.note_on_velocity(), velocity);
    for centred in [
        note.pitchbend(),
        note.pressure(),
        note.initial_timbre(),
        note.timbre(),
    ] {
        assert_eq!(centred, MpeValue::centre_value());
    }
    assert_eq!(note.note_off_velocity(), MpeValue::min_value());
    assert_eq!(note.total_pitchbend_semitones(), 0.0);
    assert_eq!(note.key_state(), MpeKeyState::KeyDown);
}

#[test]
fn b1_a_note_refuses_bad_channels_notes_and_bends() {
    let velocity = MpeValue::max_value();
    for (channel, note) in [(0, 60), (17, 60), (2, 128)] {
        assert_eq!(
            MpeNote::new(1, channel, note, velocity),
            Err(MpeError::ValueOutOfRange)
        );
    }
    let note = MpeNote::new(1, 16, 127, velocity).unwrap();
    for bad in [f64::NAN, f64::INFINITY] {
        assert!(note.with_total_pitchbend_semitones(bad).is_err());
    }
}

#[test]
fn b1_builders_change_only_their_own_dimension() {
    let base = MpeNote::new(1, 2, 60, MpeValue::max_value()).unwrap();
    let (low, high) = (MpeValue::min_value(), MpeValue::max_value());
    let note = base
        .with_pitchbend(low)
        .with_pressure(high)
        .with_initial_timbre(low);
    assert_eq!((note.pitchbend(), note.pressure()), (low, high));
    assert_eq!((note.initial_timbre(), note.timbre()), (low, low));
    assert_eq!(note.total_pitchbend_semitones(), 0.0);
    assert_eq!(note.note_id(), base.note_id());
}

#[test]
fn b1_frequency_uses_the_note_number_and_the_total_pitchbend() {
    let note = |n, bend| {
        MpeNote::new(1, 2, n, MpeValue::max_value())
            .unwrap()
            .with_total_pitchbend_semitones(bend)
            .unwrap()
    };
    assert_eq!(note(69, 0.0).frequency_hz(440.0), 440.0);
    assert_eq!(note(69, 0.0).frequency_hz(432.0), 432.0);
    assert_eq!(note(69, -12.0).frequency_hz(440.0), 220.0);
    // Middle C is 261.6256 Hz in equal temperament.
    assert!((note(60, 0.0).frequency_hz(440.0) - 261.625_565).abs() < 1e-5);
    let bent = note(59, 1.0).frequency_hz(440.0);
    assert!((bent - note(60, 0.0).frequency_hz(440.0)).abs() < 1e-9);
}

#[test]
fn b1_key_state_combines_key_and_pedal() {
    let states = [
        (MpeKeyState::Off, false, false),
        (MpeKeyState::KeyDown, true, false),
        (MpeKeyState::Sustained, false, true),
        (MpeKeyState::KeyDownAndSustained, true, true),
    ];
    for (state, key_down, sustained) in states {
        assert_eq!(MpeKeyState::from_parts(key_down, sustained), state);
        assert_eq!(
            (state.is_key_down(), state.is_sustained()),
            (key_down, sustained)
        );
    }
}

#[test]
fn b6_every_error_code_is_catalogued() {
    let catalogue = include_str!("../../../../errors/mpe.toml");
    let codes: Vec<&str> = catalogue
        .lines()
        .filter_map(|l| l.trim().strip_prefix("code = \"")?.strip_suffix('"'))
        .collect();
    let used = [
        MpeError::ValueOutOfRange,
        MpeError::InvalidZone,
        MpeError::NoteTableFull,
        MpeError::OutOfMemory,
    ]
    .map(|e| e.code().as_str());
    assert_eq!(codes, used);
}
