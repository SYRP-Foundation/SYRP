// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Tests for work/specs/WP-2.1-06.md, B2: `MpeZone` and `MpeZoneLayout`.

use std::sync::{Arc, Mutex};

use proptest::prelude::*;
use syrp_midi::{MidiBuffer, MidiMessage};
use syrp_mpe::{MpeError, MpeZone, MpeZoneKind, MpeZoneLayout, MpeZoneLayoutListener};

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

/// Records the member channel counts of every reported layout.
#[derive(Default)]
struct Log(Mutex<Vec<(u8, u8)>>);

impl MpeZoneLayoutListener for Log {
    fn zone_layout_changed(&self, layout: &MpeZoneLayout) {
        self.0.lock().unwrap().push(sizes(layout));
    }
}

fn sizes(layout: &MpeZoneLayout) -> (u8, u8) {
    (
        layout.lower_zone().member_channel_count(),
        layout.upper_zone().member_channel_count(),
    )
}

fn ranges(zone: MpeZone) -> (u8, u8) {
    (
        zone.per_note_pitchbend_range(),
        zone.master_pitchbend_range(),
    )
}

/// Feeds control changes, each (channel, controller, value).
fn feed(layout: &mut MpeZoneLayout, controls: &[(u8, u8, u8)]) {
    for &(channel, controller, value) in controls {
        layout
            .process_next_midi_event(&MidiMessage::controller(channel, controller, value).unwrap());
    }
}

/// Selects RPN `parameter` on `channel` and enters `value`.
fn rpn(channel: u8, parameter: u8, value: u8) -> [(u8, u8, u8); 3] {
    [
        (channel, 101, 0),
        (channel, 100, parameter),
        (channel, 6, value),
    ]
}

#[test]
fn b2_zones_count_up_from_channel_2_and_down_from_channel_15() {
    let lower = MpeZone::new(MpeZoneKind::Lower, 3, 48, 2).unwrap();
    let upper = MpeZone::new(MpeZoneKind::Upper, 3, 48, 2).unwrap();
    assert_eq!((lower.master_channel(), upper.master_channel()), (1, 16));
    assert_eq!(lower.member_channels().collect::<Vec<_>>(), [2, 3, 4]);
    assert_eq!(upper.member_channels().collect::<Vec<_>>(), [15, 14, 13]);
    for channel in 0..=17 {
        assert_eq!(lower.is_member_channel(channel), (2..=4).contains(&channel));
        assert_eq!(
            upper.is_member_channel(channel),
            (13..=15).contains(&channel)
        );
        assert_eq!(lower.is_using(channel), (1..=4).contains(&channel));
        assert_eq!(upper.is_using(channel), (13..=16).contains(&channel));
    }
}

#[test]
fn b2_a_full_zone_uses_the_other_master_channel_and_an_inactive_one_uses_none() {
    let lower = MpeZone::new(MpeZoneKind::Lower, 15, 48, 2).unwrap();
    let upper = MpeZone::new(MpeZoneKind::Upper, 15, 48, 2).unwrap();
    assert!(lower.is_member_channel(16) && !lower.is_member_channel(1));
    assert!(upper.is_member_channel(1) && !upper.is_member_channel(16));
    for kind in [MpeZoneKind::Lower, MpeZoneKind::Upper] {
        let off = MpeZone::inactive(kind);
        assert!((0..=17).all(|c| !off.is_using(c) && !off.is_member_channel(c)));
        assert_eq!((off.is_active(), ranges(off)), (false, (48, 2)));
    }
}

#[test]
fn b2_invalid_zones_are_refused_and_change_nothing() {
    let mut layout = MpeZoneLayout::new();
    layout.set_lower_zone(5, 24, 3).unwrap();
    let before = layout.clone();
    for (members, per_note, master) in [(16, 48, 2), (4, 97, 2), (4, 48, 97)] {
        let refused = Err(MpeError::InvalidZone);
        assert_eq!(layout.set_lower_zone(members, per_note, master), refused);
        assert_eq!(layout.set_upper_zone(members, per_note, master), refused);
    }
    assert_eq!(layout, before);
    layout.set_lower_zone(15, 96, 96).unwrap();
}

#[test]
fn b2_the_newest_zone_shrinks_or_turns_off_the_other() {
    // (upper members, then lower members) -> upper members left
    for (upper, lower, left) in [
        (7, 7, 7),
        (7, 8, 6),
        (15, 1, 13),
        (4, 14, 0),
        (4, 15, 0),
        (15, 0, 15),
    ] {
        let mut a = MpeZoneLayout::new();
        a.set_upper_zone(upper, 24, 2).unwrap();
        a.set_lower_zone(lower, 48, 2).unwrap();
        assert_eq!(sizes(&a), (lower, left));
        // A zone that only shrank keeps its ranges.
        let expected = if left > 0 { 24 } else { 48 };
        assert_eq!(a.upper_zone().per_note_pitchbend_range(), expected);
        // The mirror image.
        let mut b = MpeZoneLayout::new();
        b.set_lower_zone(upper, 24, 2).unwrap();
        b.set_upper_zone(lower, 48, 2).unwrap();
        assert_eq!(sizes(&b), (left, lower));
    }
}

#[test]
fn b2_clearing_turns_mpe_off() {
    let mut layout = MpeZoneLayout::new();
    assert!(!layout.is_active());
    layout.set_upper_zone(3, 48, 2).unwrap();
    assert!(layout.is_active());
    layout.clear_all_zones();
    assert!(!layout.is_active());
    assert_eq!(layout, MpeZoneLayout::default());
}

#[test]
fn b2_configuration_messages_set_and_clear_zones_with_default_ranges() {
    let mut layout = MpeZoneLayout::new();
    layout.set_lower_zone(3, 12, 12).unwrap();
    feed(&mut layout, &rpn(1, 6, 7));
    feed(&mut layout, &rpn(16, 6, 7));
    assert_eq!(sizes(&layout), (7, 7));
    assert_eq!(ranges(layout.lower_zone()), (48, 2));
    feed(&mut layout, &rpn(16, 6, 10));
    assert_eq!(sizes(&layout), (4, 10));
    feed(&mut layout, &rpn(1, 6, 0));
    assert_eq!(sizes(&layout), (0, 10));
}

#[test]
fn b2_invalid_or_unrelated_messages_are_ignored() {
    let mut layout = MpeZoneLayout::new();
    layout.set_lower_zone(5, 48, 2).unwrap();
    let before = layout.clone();
    feed(&mut layout, &rpn(2, 6, 7)); // not a master channel
    feed(&mut layout, &rpn(1, 6, 16)); // more than 15 members
    feed(&mut layout, &rpn(1, 0, 97)); // range above 96
    feed(&mut layout, &rpn(12, 0, 7)); // no zone uses channel 12
    feed(&mut layout, &rpn(16, 0, 7)); // the upper zone is off
    feed(&mut layout, &rpn(1, 1, 7)); // another RPN
    feed(&mut layout, &[(1, 99, 0), (1, 98, 6), (1, 6, 7)]); // an NRPN
    for message in [
        MidiMessage::note_on(1, 60, 1).unwrap(),
        MidiMessage::sysex(&[1, 2]).unwrap(),
    ] {
        layout.process_next_midi_event(&message);
    }
    assert_eq!(layout, before);
}

#[test]
fn b2_the_data_entry_lsb_is_unused() {
    let mut layout = MpeZoneLayout::new();
    feed(
        &mut layout,
        &[(1, 101, 0), (1, 100, 6), (1, 38, 99), (1, 6, 4)],
    );
    assert_eq!(sizes(&layout), (4, 0));
    feed(
        &mut layout,
        &[(3, 101, 0), (3, 100, 0), (3, 38, 50), (3, 6, 24)],
    );
    assert_eq!(ranges(layout.lower_zone()), (24, 2));
}

#[test]
fn b2_pitchbend_range_goes_to_the_master_or_to_the_whole_zone() {
    let mut layout = MpeZoneLayout::new();
    layout.set_lower_zone(4, 48, 2).unwrap();
    layout.set_upper_zone(4, 48, 2).unwrap();
    feed(&mut layout, &rpn(1, 0, 5));
    feed(&mut layout, &rpn(4, 0, 24));
    feed(&mut layout, &rpn(16, 0, 7));
    feed(&mut layout, &rpn(12, 0, 96));
    assert_eq!(ranges(layout.lower_zone()), (24, 5));
    assert_eq!(ranges(layout.upper_zone()), (96, 7));
    // Channel 16 as a member of a full lower zone sets the per-note range.
    layout.set_lower_zone(15, 48, 2).unwrap();
    feed(&mut layout, &rpn(16, 0, 36));
    assert_eq!(ranges(layout.lower_zone()), (36, 2));
}

#[test]
fn b2_listeners_hear_changes_only_and_are_not_cloned() {
    let log = Arc::new(Log::default());
    let mut layout = MpeZoneLayout::new();
    layout.add_listener(log.clone());
    layout.set_lower_zone(5, 48, 2).unwrap();
    layout.set_lower_zone(5, 48, 2).unwrap(); // the same again
    layout.set_upper_zone(12, 48, 2).unwrap(); // both zones change: one report
    feed(&mut layout, &rpn(1, 6, 6));
    layout.clone().clear_all_zones();
    layout.clear_all_zones();
    layout.clear_all_zones();
    assert_eq!(*log.0.lock().unwrap(), [(5, 0), (2, 12), (6, 8), (0, 0)]);

    let listener: Arc<dyn MpeZoneLayoutListener> = log.clone();
    assert!(layout.remove_listener(&listener));
    assert!(!layout.remove_listener(&listener));
    layout.set_lower_zone(1, 48, 2).unwrap();
    assert_eq!(log.0.lock().unwrap().len(), 4);
}

#[test]
fn b2_following_a_buffer_never_allocates() {
    let mut buffer = MidiBuffer::new();
    for (channel, controller, value) in rpn(1, 6, 9).into_iter().chain(rpn(16, 6, 9)) {
        buffer
            .add_event(&[0xB0 | (channel - 1), controller, value], 0)
            .unwrap();
    }
    let mut layout = MpeZoneLayout::new();
    syrp_rt::no_alloc(|| {
        layout.process_next_midi_buffer(&buffer);
        layout.set_lower_zone(3, 48, 2).unwrap();
    });
    assert_eq!(sizes(&layout), (3, 9));
}

proptest! {
    // A proptest macro block: it generates and shrinks the operation sequences.
    #[test]
    fn b2_zones_never_share_a_channel_and_the_newest_gets_what_it_asked_for(
        ops in prop::collection::vec((any::<bool>(), 0u8..=15, 0u8..=96, 0u8..=96), 1..12)
    ) {
        let mut layout = MpeZoneLayout::new();
        for (lower, members, per_note, master) in ops {
            let zone = if lower {
                layout.set_lower_zone(members, per_note, master).unwrap();
                layout.lower_zone()
            } else {
                layout.set_upper_zone(members, per_note, master).unwrap();
                layout.upper_zone()
            };
            prop_assert_eq!(zone.member_channel_count(), members);
            if members > 0 {
                prop_assert_eq!(ranges(zone), (per_note, master));
            }
            for channel in 1..=16 {
                let (l, u) = (layout.lower_zone(), layout.upper_zone());
                prop_assert!(!(l.is_using(channel) && u.is_using(channel)));
                prop_assert_eq!(layout.zone_using(channel).is_some(), l.is_using(channel) || u.is_using(channel));
            }
        }
    }
}
