// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Tests for work/specs/WP-2.1-06.md, B4 (`MpeMessages`) and B6 (streams and dependencies).

use proptest::prelude::*;
use syrp_midi::{MidiData, MidiMessage};
use syrp_mpe::{MpeError, MpeInstrument, MpeMessages, MpeZoneLayout};

/// The control changes as (channel, controller, value).
fn controls(messages: &[MidiMessage]) -> Vec<(u8, u8, u8)> {
    messages
        .iter()
        .map(|m| {
            (
                m.channel().unwrap(),
                m.controller_number().unwrap(),
                m.controller_value().unwrap(),
            )
        })
        .collect()
}

fn feed(layout: &mut MpeZoneLayout, messages: &[MidiMessage]) {
    for message in messages {
        layout.process_next_midi_event(message);
    }
}

#[test]
fn b4_a_zone_is_a_configuration_message_then_its_ranges() {
    let rpn = |channel, parameter, value| {
        [
            (channel, 101, 0),
            (channel, 100, parameter),
            (channel, 6, value),
            (channel, 38, 0),
        ]
    };
    let lower = MpeMessages::set_lower_zone(2, 24, 3).unwrap();
    let expected = [rpn(1, 6, 2), rpn(2, 0, 24), rpn(3, 0, 24), rpn(1, 0, 3)].concat();
    assert_eq!(controls(&lower), expected);
    let upper = MpeMessages::set_upper_zone(1, 48, 2).unwrap();
    let expected = [rpn(16, 6, 1), rpn(15, 0, 48), rpn(16, 0, 2)].concat();
    assert_eq!(controls(&upper), expected);
    let off = MpeMessages::set_lower_zone(0, 24, 3).unwrap();
    assert_eq!(controls(&off), rpn(1, 6, 0));
}

#[test]
fn b4_range_builders_change_one_range_of_one_zone() {
    let mut layout = MpeZoneLayout::new();
    layout.set_lower_zone(4, 48, 2).unwrap();
    layout.set_upper_zone(4, 48, 2).unwrap();
    feed(
        &mut layout,
        &MpeMessages::set_lower_zone_per_note_pitchbend_range(11).unwrap(),
    );
    feed(
        &mut layout,
        &MpeMessages::set_upper_zone_per_note_pitchbend_range(12).unwrap(),
    );
    feed(
        &mut layout,
        &MpeMessages::set_lower_zone_master_pitchbend_range(13).unwrap(),
    );
    feed(
        &mut layout,
        &MpeMessages::set_upper_zone_master_pitchbend_range(14).unwrap(),
    );
    let mut expected = MpeZoneLayout::new();
    expected.set_lower_zone(4, 11, 13).unwrap();
    expected.set_upper_zone(4, 12, 14).unwrap();
    assert_eq!(layout, expected);
}

#[test]
fn b4_clearing_turns_zones_off() {
    let mut layout = MpeZoneLayout::new();
    layout.set_lower_zone(4, 48, 2).unwrap();
    layout.set_upper_zone(4, 48, 2).unwrap();
    let mut one = layout.clone();
    feed(&mut one, &MpeMessages::clear_lower_zone());
    assert!(!one.lower_zone().is_active() && one.upper_zone().is_active());
    feed(&mut one, &MpeMessages::clear_upper_zone());
    assert!(!one.is_active());
    feed(&mut layout, &MpeMessages::clear_all_zones());
    assert!(!layout.is_active());
}

#[test]
fn b4_invalid_zones_and_ranges_are_refused() {
    for (members, per_note, master) in [(16, 48, 2), (3, 97, 2), (3, 48, 97)] {
        let refused = Err(MpeError::InvalidZone);
        assert_eq!(
            MpeMessages::set_lower_zone(members, per_note, master),
            refused
        );
        assert_eq!(
            MpeMessages::set_upper_zone(members, per_note, master),
            refused
        );
    }
    for build in [
        MpeMessages::set_lower_zone_per_note_pitchbend_range,
        MpeMessages::set_upper_zone_per_note_pitchbend_range,
        MpeMessages::set_lower_zone_master_pitchbend_range,
        MpeMessages::set_upper_zone_master_pitchbend_range,
    ] {
        assert!(build(96).is_ok());
        assert_eq!(build(97), Err(MpeError::ValueOutOfRange));
    }
}

prop_compose! {
    /// A layout reached by setting both zones, in either order.
    fn layout()(
        lower in (0u8..=15, 0u8..=96, 0u8..=96),
        upper in (0u8..=15, 0u8..=96, 0u8..=96),
        lower_first in any::<bool>(),
    ) -> MpeZoneLayout {
        let mut layout = MpeZoneLayout::new();
        for step in [lower_first, !lower_first] {
            if step {
                layout.set_lower_zone(lower.0, lower.1, lower.2).unwrap();
            } else {
                layout.set_upper_zone(upper.0, upper.1, upper.2).unwrap();
            }
        }
        layout
    }
}

proptest! {
    // A proptest macro block: it generates and shrinks the layouts.
    #[test]
    fn b4_messages_reproduce_any_layout_from_any_other(target in layout(), start in layout()) {
        let messages = MpeMessages::set_zone_layout(&target);
        let mut device = start.clone();
        feed(&mut device, &messages);
        prop_assert_eq!(&device, &target);

        let mut instrument = MpeInstrument::new();
        instrument.set_zone_layout(&start);
        for message in &messages {
            instrument.process_next_midi_event(message).unwrap();
        }
        prop_assert_eq!(instrument.zone_layout(), &target);
    }
}

#[test]
fn b6_two_zones_play_side_by_side_from_one_stream() {
    let mut mpe = MpeInstrument::new();
    let mut stream = MpeMessages::set_lower_zone(7, 48, 2).unwrap();
    stream.extend(MpeMessages::set_upper_zone(7, 24, 12).unwrap());
    stream.push(MidiMessage::note_on(2, 60, 80).unwrap());
    stream.push(MidiMessage::note_on(15, 72, 80).unwrap());
    stream.push(MidiMessage::pitch_bend(1, 16383).unwrap());
    stream.push(MidiMessage::pitch_bend(16, 0).unwrap());
    stream.push(MidiMessage::pitch_bend(15, 16383).unwrap());
    for message in &stream {
        mpe.process_next_midi_event(message).unwrap();
    }
    let totals: Vec<f64> = mpe.notes().map(|n| n.total_pitchbend_semitones()).collect();
    assert_eq!(totals, [2.0, 12.0]);
    // MPE goes off: every note ends.
    for message in MpeMessages::clear_all_zones() {
        mpe.process_next_midi_event(&message).unwrap();
    }
    assert_eq!(mpe.num_playing_notes(), 0);
}

#[test]
fn b6_dependencies_are_the_ones_the_spec_lists() {
    let allowed = ["syrp-error", "syrp-midi", "syrp-midi-utils", "syrp-rt"];
    let names: Vec<&str> = include_str!("../Cargo.toml")
        .lines()
        .map(str::trim)
        .skip_while(|l| *l != "[dependencies]")
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        .filter_map(|l| Some(l.split_once(" = ")?.0))
        .collect();
    assert!(!names.is_empty());
    assert!(names.iter().all(|name| allowed.contains(name)), "{names:?}");
}
