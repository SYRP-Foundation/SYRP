// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Tests for work/specs/WP-2.1-06.md, B5: `MpeChannelAssigner` and `MpeChannelRemapper`.

use proptest::prelude::*;
use syrp_midi::{MidiData, MidiMessage};
use syrp_mpe::{MpeChannelAssigner, MpeChannelRemapper, MpeError, MpeZone, MpeZoneKind};

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

fn zone(kind: MpeZoneKind, members: u8) -> MpeZone {
    MpeZone::new(kind, members, 48, 2).unwrap()
}

fn assigner(members: u8) -> MpeChannelAssigner {
    MpeChannelAssigner::new(zone(MpeZoneKind::Lower, members)).unwrap()
}

fn assign(assigner: &mut MpeChannelAssigner, notes: &[u8]) -> Vec<u8> {
    notes
        .iter()
        .map(|n| assigner.find_channel_for_new_note(*n).unwrap())
        .collect()
}

#[test]
fn b5_new_notes_go_round_the_free_channels() {
    let mut a = assigner(3);
    assert_eq!(assign(&mut a, &[60, 61]), [2, 3]);
    a.note_off(60, None).unwrap();
    a.note_off(61, None).unwrap();
    // Channel 2 is free, but channel 4 comes next.
    assert_eq!(assign(&mut a, &[62, 63, 64]), [4, 2, 3]);
    let mut upper = MpeChannelAssigner::new(zone(MpeZoneKind::Upper, 3)).unwrap();
    assert_eq!(assign(&mut upper, &[60, 61, 62]), [15, 14, 13]);
}

#[test]
fn b5_a_repeated_note_reuses_its_last_channel_when_free() {
    let mut a = assigner(4);
    assert_eq!(assign(&mut a, &[60, 61]), [2, 3]);
    a.note_off(60, None).unwrap();
    assert_eq!(assign(&mut a, &[60]), [2]);
    // Still playing there, so the same note again needs another channel.
    assert_eq!(assign(&mut a, &[60]), [4]);
    a.all_notes_off();
    assert_eq!(assign(&mut a, &[61]), [3]);
}

#[test]
fn b5_full_channels_share_with_the_closest_different_note() {
    let mut a = assigner(3);
    assert_eq!(assign(&mut a, &[40, 60, 80]), [2, 3, 4]);
    assert_eq!(assign(&mut a, &[75]), [4]);
    assert_eq!(assign(&mut a, &[60]), [4]); // 75 is closer to 60 than 40 is
    assert_eq!(assign(&mut a, &[50]), [2]); // 40 and 60 tie: channel 2 comes first
    // Every channel plays only this note: take them in turn.
    let mut same = assigner(2);
    assert_eq!(assign(&mut same, &[60, 60, 60, 60]), [2, 3, 2, 3]);
}

#[test]
fn b5_ties_go_to_the_channel_with_fewer_notes_syrp_choice() {
    let mut a = assigner(2);
    assert_eq!(assign(&mut a, &[50, 70, 45]), [2, 3, 2]);
    assert_eq!(assign(&mut a, &[60]), [3]); // 50 and 70 are both 10 away
}

#[test]
fn b5_existing_notes_are_found_until_their_note_off() {
    let mut a = assigner(3);
    assert_eq!(assign(&mut a, &[60, 60]), [2, 3]);
    assert_eq!(a.find_channel_for_existing_note(60), Some(2));
    a.note_off(60, Some(4)).unwrap(); // not playing there
    a.note_off(60, Some(2)).unwrap();
    assert_eq!(a.find_channel_for_existing_note(60), Some(3));
    a.note_off(60, None).unwrap();
    assert_eq!(a.find_channel_for_existing_note(60), None);
    assert_eq!(a.find_channel_for_existing_note(200), None);
}

#[test]
fn b5_legacy_ranges_and_bad_arguments() {
    let mut a = MpeChannelAssigner::for_channel_range(1..=16).unwrap();
    let all: Vec<u8> = (1..=16).collect();
    assert_eq!(assign(&mut a, &(40..56).collect::<Vec<_>>()), all);
    #[allow(
        clippy::reversed_empty_ranges,
        reason = "the empty range is the case tested"
    )]
    for range in [0..=4, 3..=17, 5..=4] {
        let refused = MpeChannelAssigner::for_channel_range(range).unwrap_err();
        assert_eq!(refused, MpeError::ValueOutOfRange);
    }
    let off = MpeZone::inactive(MpeZoneKind::Lower);
    assert_eq!(
        MpeChannelAssigner::new(off).unwrap_err(),
        MpeError::InvalidZone
    );
    assert_eq!(
        MpeChannelRemapper::new(off).unwrap_err(),
        MpeError::InvalidZone
    );
    let bad = MpeError::ValueOutOfRange;
    assert_eq!(a.find_channel_for_new_note(128), Err(bad));
    assert_eq!(a.note_off(128, None), Err(bad));
}

#[test]
fn b5_clashing_sources_get_their_own_channels() {
    let mut r = MpeChannelRemapper::new(zone(MpeZoneKind::Lower, 4)).unwrap();
    assert_eq!([2, 3].map(|c| r.remap_channel(c, 1)), [2, 3]);
    assert_eq!([2, 3].map(|c| r.remap_channel(c, 2)), [5, 4]);
    // Mappings are stable.
    assert_eq!([3, 2].map(|c| r.remap_channel(c, 2)), [4, 5]);
    assert_eq!([2, 3].map(|c| r.remap_channel(c, 1)), [2, 3]);
    // A third source takes the channel used longest ago (source 2's channel 3).
    assert_eq!(r.remap_channel(2, 3), 4);
    r.clear_source(1);
    assert_eq!(r.remap_channel(3, 4), 3);
    r.clear_channel(5);
    assert_eq!(r.remap_channel(5, 4), 5);
    r.reset();
    assert_eq!(r.remap_channel(4, 9), 4);
}

#[test]
fn b5_master_foreign_and_non_mpe_messages_stay_put() {
    let mut r = MpeChannelRemapper::new(zone(MpeZoneKind::Upper, 4)).unwrap();
    for channel in [0, 1, 11, 16, 17] {
        for source in [1, 2] {
            assert_eq!(r.remap_channel(channel, source), channel);
        }
    }
    r.remap_channel(15, 1);
    assert_eq!(r.remap_channel(15, MpeChannelRemapper::NOT_MPE), 15);
    let mut sysex = MidiMessage::sysex(&[1]).unwrap();
    let before = sysex.clone();
    r.remap_midi_channel_if_needed(&mut sysex, 2);
    assert_eq!(sysex, before);
}

#[test]
fn b5_remapping_a_message_changes_only_its_channel() {
    let mut r = MpeChannelRemapper::new(zone(MpeZoneKind::Lower, 4)).unwrap();
    r.remap_channel(2, 1);
    for (mut message, moved) in [
        (MidiMessage::note_on(2, 60, 99).unwrap(), vec![0x94, 60, 99]),
        (MidiMessage::channel_pressure(2, 7).unwrap(), vec![0xD4, 7]),
        (MidiMessage::pitch_bend(2, 129).unwrap(), vec![0xE4, 1, 1]),
    ] {
        message.set_timestamp(1.5);
        let mut own = message.clone();
        r.remap_midi_channel_if_needed(&mut own, 1);
        assert_eq!(own, message);
        r.remap_midi_channel_if_needed(&mut message, 2);
        assert_eq!((message.bytes(), message.timestamp()), (&moved[..], 1.5));
    }
}

#[test]
fn b5_choosing_channels_never_allocates() {
    let mut a = assigner(15);
    let mut r = MpeChannelRemapper::new(zone(MpeZoneKind::Lower, 15)).unwrap();
    syrp_rt::no_alloc(|| {
        for note in 0..40 {
            let channel = a.find_channel_for_new_note(note).unwrap();
            r.remap_channel(channel, 1 + u32::from(note) % 3);
        }
        a.note_off(3, None).unwrap();
        a.all_notes_off();
        r.clear_source(1);
    });
}

proptest! {
    // A proptest macro block: it generates and shrinks the operation sequences.
    #[test]
    fn b5_notes_share_a_channel_only_when_none_is_free(
        members in 1u8..=15,
        ops in prop::collection::vec((any::<bool>(), 0u8..128), 1..80),
    ) {
        let mut a = assigner(members);
        let mut playing: Vec<(u8, u8)> = Vec::new();
        for (on, note) in ops {
            if on {
                let channel = a.find_channel_for_new_note(note).unwrap();
                prop_assert!((2..2 + members).contains(&channel));
                let busy = |c: u8| playing.iter().any(|p| p.0 == c);
                let any_free = (2..2 + members).any(|c| !busy(c));
                prop_assert!(!(any_free && busy(channel)));
                playing.retain(|p| *p != (channel, note));
                playing.push((channel, note));
            } else if let Some(channel) = a.find_channel_for_existing_note(note) {
                prop_assert!(playing.contains(&(channel, note)));
                a.note_off(note, Some(channel)).unwrap();
                playing.retain(|p| *p != (channel, note));
            } else {
                prop_assert!(playing.iter().all(|p| p.1 != note));
            }
        }
    }

    #[test]
    fn b5_two_sources_never_share_a_channel_at_once(
        uses in prop::collection::vec((2u8..=9, 1u32..=2), 1..60),
    ) {
        // At most 8 + 7 source channels, so all of them fit in the 15 member channels.
        let mut r = MpeChannelRemapper::new(zone(MpeZoneKind::Lower, 15)).unwrap();
        let mut seen: Vec<((u8, u32), u8)> = Vec::new();
        for (channel, source) in uses {
            let channel = if source == 2 { channel.min(8) } else { channel };
            let target = r.remap_channel(channel, source);
            let key = (channel, source);
            match seen.iter().find(|(k, _)| *k == key) {
                Some((_, before)) => prop_assert_eq!(*before, target),
                None => {
                    prop_assert!(seen.iter().all(|(_, t)| *t != target));
                    seen.push((key, target));
                }
            }
        }
    }
}
