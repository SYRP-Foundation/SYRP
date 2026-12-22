// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Tests for work/specs/WP-2.1-09.md: B1 (scaling), B2 (MIDI 1.0 to 2.0) and B3 (back).

use proptest::prelude::*;
use syrp_midi::{SysExStatus, UmpPacket};
use syrp_midi_utils::MidiRpnGenerator;
use syrp_midi_utils::ump::{Midi1ToMidi2Translator, midi2_to_midi1, scale_down, scale_up};
use syrp_rt::{RtSafe, no_alloc};

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

/// A MIDI 1.0 channel voice packet in group 0.
fn m1(status: u8, d1: u8, d2: u8) -> UmpPacket {
    UmpPacket::midi1_channel_voice(0, status, d1, d2).unwrap()
}

/// Control changes on channel 1 of group 0.
fn ccs(list: &[(u8, u8)]) -> Vec<UmpPacket> {
    list.iter().map(|(c, v)| m1(0xB0, *c, *v)).collect()
}

fn up_with(t: &mut Midi1ToMidi2Translator, packets: &[UmpPacket]) -> Vec<UmpPacket> {
    let mut out = Vec::new();
    for p in packets {
        t.translate(*p, |q| out.push(q));
    }
    out
}

fn up(packets: &[UmpPacket]) -> Vec<UmpPacket> {
    up_with(&mut Midi1ToMidi2Translator::new(), packets)
}

fn down(packets: &[UmpPacket]) -> Vec<UmpPacket> {
    let mut out = Vec::new();
    for p in packets {
        midi2_to_midi1(*p, |q| out.push(q));
    }
    out
}

fn words(packets: &[UmpPacket]) -> Vec<u32> {
    packets.iter().flat_map(|p| p.words().to_vec()).collect()
}

/// A registered (0x2) or assignable (0x3) controller on channel 1 with a 14-bit value.
fn parameter(opcode: u8, index: u16, msb: u32, lsb: u32) -> UmpPacket {
    let value = scale_up((msb << 7) | lsb, 14, 32);
    UmpPacket::midi2_channel_voice(0, opcode, 1, index, value).unwrap()
}

#[test]
fn b1_minimum_centre_and_maximum_map_exactly() {
    for source in 2..32 {
        for dest in source + 1..=32 {
            let max = |bits: u32| u32::MAX >> (32 - bits);
            assert_eq!(scale_up(0, source, dest), 0);
            assert_eq!(scale_up(1 << (source - 1), source, dest), 1 << (dest - 1));
            assert_eq!(scale_up(max(source), source, dest), max(dest));
            assert_eq!(scale_down(max(dest), dest, source), max(source));
            assert_eq!(scale_down(1 << (dest - 1), dest, source), 1 << (source - 1));
        }
    }
}

#[test]
fn b1_every_7_and_14_bit_value_round_trips_in_order() {
    for source in [7, 14] {
        for dest in [16, 32] {
            let mut last = None;
            for v in 0..1_u32 << source {
                let wide = scale_up(v, source, dest);
                assert_eq!(scale_down(wide, dest, source), v, "{source} to {dest}");
                assert!(
                    last < Some(wide),
                    "{v} from {source} to {dest} not increasing"
                );
                last = Some(wide);
            }
        }
    }
}

#[test]
fn b1_upper_half_repeats_the_low_bits() {
    // 100 = 0b110_0100: 100100 repeated after the top bit.
    assert_eq!(scale_up(100, 7, 16), 0b1100_1001_0010_0100);
    assert_eq!(scale_up(65, 7, 32), 0x8208_2082);
    assert_eq!(scale_up(63, 7, 16), 63 << 9);
    // 7 to 14 bits: one full pattern and one bit more.
    assert_eq!(scale_up(100, 7, 14), 0b11_0010_0100_1001);
}

#[test]
fn b1_odd_widths_and_oversized_values_never_panic() {
    assert_eq!((scale_up(1, 1, 16), scale_up(0, 1, 16)), (0xFFFF, 0));
    assert_eq!(scale_up(0xFF, 7, 16), 0xFFFF); // high bits ignored
    assert_eq!(scale_up(100, 7, 7), 100);
    assert_eq!(scale_up(0x1234, 16, 7), 0x1234); // not wider: unchanged
    assert_eq!(scale_down(100, 7, 16), 100);
    for bits in [0, 1, 32, 33, u32::MAX] {
        for other in [0, 1, 7, 32, 33, u32::MAX] {
            let _ = (
                scale_up(u32::MAX, bits, other),
                scale_down(u32::MAX, bits, other),
            );
        }
    }
}

#[test]
fn b2_channel_voice_messages_widen() {
    let out = up(&[
        m1(0x93, 60, 100),
        m1(0x83, 60, 64),
        m1(0xA3, 60, 127),
        m1(0xB3, 7, 64),
        m1(0xC3, 5, 0),
        m1(0xD3, 127, 0),
        m1(0xE3, 0, 64),
        m1(0xE3, 127, 127),
    ]);
    let expected = [
        [0x4093_3C00, 0xC924_0000],
        [0x4083_3C00, 0x8000_0000],
        [0x40A3_3C00, 0xFFFF_FFFF],
        [0x40B3_0700, 0x8000_0000],
        [0x40C3_0000, 0x0500_0000],
        [0x40D3_0000, 0xFFFF_FFFF],
        [0x40E3_0000, 0x8000_0000],
        [0x40E3_0000, 0xFFFF_FFFF],
    ];
    assert_eq!(words(&out), expected.concat());
}

#[test]
fn b2_note_on_with_velocity_zero_becomes_note_off() {
    assert_eq!(words(&up(&[m1(0x90, 60, 0)])), [0x4080_3C00, 0x8000_0000]);
}

#[test]
fn b2_rpn_and_nrpn_become_registered_and_assignable_controllers() {
    let out = up(&ccs(&[(101, 1), (100, 2), (6, 3), (38, 4)]));
    assert_eq!(out, [parameter(0x2, 0x0102, 3, 4)]);
    let out = up(&ccs(&[(98, 2), (99, 1), (6, 100), (38, 127)]));
    assert_eq!(out, [parameter(0x3, 0x0102, 100, 127)]);
}

#[test]
fn b2_msb_without_lsb_is_sent_when_the_sequence_moves_on() {
    let mut t = Midi1ToMidi2Translator::new();
    assert!(up_with(&mut t, &ccs(&[(101, 0), (100, 0), (6, 2)])).is_empty());
    // Another MSB releases the first one.
    assert_eq!(up_with(&mut t, &ccs(&[(6, 3)])), [parameter(0x2, 0, 2, 0)]);
    // So does selecting a parameter, here the null one, and only once.
    let out = up_with(&mut t, &ccs(&[(101, 127), (100, 127)]));
    assert_eq!(out, [parameter(0x2, 0, 3, 0)]);
    for release in 98..=101 {
        let out = up(&ccs(&[(99, 0), (98, 9), (6, 2), (release, 1)]));
        assert_eq!(out, [parameter(0x3, 9, 2, 0)], "controller {release}");
    }
    // Other messages do not release it.
    let mut held = ccs(&[(101, 0), (100, 0), (6, 2), (7, 0)]);
    held.push(m1(0x90, 60, 1));
    assert_eq!(up(&held).len(), 2);
}

#[test]
fn b2_repeated_lsb_keeps_the_msb() {
    let out = up(&ccs(&[
        (101, 0),
        (100, 1),
        (6, 64),
        (38, 1),
        (38, 2),
        (6, 65),
        (38, 0),
    ]));
    let expected = [(64, 1), (64, 2), (65, 0)].map(|(m, l)| parameter(0x2, 1, m, l));
    assert_eq!(out, expected);
}

#[test]
fn b2_lsb_before_msb_is_one_value() {
    let out = up(&ccs(&[(99, 0), (98, 7), (38, 1), (6, 2), (38, 3), (6, 4)]));
    assert_eq!(out, [parameter(0x3, 7, 2, 1), parameter(0x3, 7, 4, 3)]);
    // The order this crate's own generator uses.
    let generated: Vec<UmpPacket> = MidiRpnGenerator::generate(1, 300, 9000, false, true)
        .unwrap()
        .iter()
        .map(|m| {
            let b = syrp_midi::MidiData::bytes(m);
            m1(b[0], b[1], b[2])
        })
        .collect();
    let index = ((300 / 128) << 8) | (300 % 128);
    assert_eq!(
        up(&generated),
        [parameter(0x2, index, 9000 >> 7, 9000 & 127)]
    );
}

#[test]
fn b2_data_entry_without_a_parameter_is_dropped() {
    assert!(up(&ccs(&[(6, 1), (38, 1), (101, 0), (6, 1), (38, 1)])).is_empty());
    assert!(up(&ccs(&[(101, 127), (100, 127), (6, 1), (38, 1), (6, 1)])).is_empty());
    // Half an RPN and half an NRPN do not make a parameter.
    assert!(up(&ccs(&[(101, 0), (98, 0), (6, 1), (38, 1)])).is_empty());
}

#[test]
fn b2_reset_all_controllers_releases_and_deselects() {
    let out = up(&ccs(&[
        (101, 0),
        (100, 0),
        (6, 2),
        (121, 0),
        (6, 3),
        (38, 3),
    ]));
    let reset = UmpPacket::midi2_channel_voice(0, 0xB, 1, 121 << 8, 0).unwrap();
    assert_eq!(out, [parameter(0x2, 0, 2, 0), reset]);
}

#[test]
fn b2_bank_select_is_attached_to_the_next_program_change() {
    let mut t = Midi1ToMidi2Translator::new();
    let mut packets = ccs(&[(0, 1), (32, 2)]);
    packets.extend([m1(0xC0, 7, 0), m1(0xC0, 8, 0)]);
    let out = up_with(&mut t, &packets);
    assert_eq!(
        words(&out),
        [0x40C0_0001, 0x0700_0102, 0x40C0_0000, 0x0800_0000]
    );
    // One byte alone keeps the other's last value.
    let out = up_with(&mut t, &[m1(0xB0, 32, 5), m1(0xC0, 9, 0)]);
    assert_eq!(words(&out), [0x40C0_0001, 0x0900_0105]);
}

#[test]
fn b2_state_is_per_group_and_channel_and_reset_clears_it() {
    let at = |group, channel: u8, d1, d2| {
        UmpPacket::midi1_channel_voice(group, 0xB0 | channel, d1, d2).unwrap()
    };
    let mut t = Midi1ToMidi2Translator::new();
    for group in 0..16 {
        for channel in 0..16 {
            let select = [
                at(group, channel, 101, group),
                at(group, channel, 100, channel),
            ];
            assert!(up_with(&mut t, &select).is_empty());
        }
    }
    for group in 0..16 {
        for channel in 0..16 {
            let out = up_with(
                &mut t,
                &[at(group, channel, 6, 0), at(group, channel, 38, 0)],
            );
            let index = u16::from_be_bytes([group, channel]);
            let expected = UmpPacket::midi2_channel_voice(group, 0x2, channel + 1, index, 0);
            assert_eq!(out, [expected.unwrap()]);
        }
    }
    up_with(&mut t, &ccs(&[(0, 1), (6, 5)]));
    t.reset();
    assert_eq!(t, Midi1ToMidi2Translator::new());
    let mut after = ccs(&[(6, 1), (38, 1)]);
    after.push(m1(0xC0, 1, 0));
    assert_eq!(words(&up_with(&mut t, &after)), [0x40C0_0000, 0x0100_0000]);
}

/// One packet of every type that neither direction changes.
fn untranslated() -> Vec<UmpPacket> {
    vec![
        UmpPacket::noop(),
        UmpPacket::utility(2, 77).unwrap(),
        UmpPacket::system(3, 0xF8, 0, 0).unwrap(),
        UmpPacket::system(3, 0xF2, 1, 2).unwrap(),
        UmpPacket::sysex7(4, SysExStatus::Start, &[1, 2, 3, 4, 5, 6]).unwrap(),
        UmpPacket::sysex8(5, SysExStatus::Complete, 1, &[0xFF]).unwrap(),
        UmpPacket::read(&[0xD010_0000, 1, 2, 3]).unwrap().0,
        UmpPacket::read(&[0xF000_0101, 1, 0, 0]).unwrap().0,
        UmpPacket::read(&[0x6000_0000]).unwrap().0,
    ]
}

#[test]
fn b2_other_packets_pass_through_unchanged() {
    let mut packets = untranslated();
    packets.push(UmpPacket::midi2_note_on(0, 1, 60, 1, 3, 9).unwrap());
    assert_eq!(up(&packets), packets);
}

#[test]
fn b3_other_packets_pass_through_unchanged() {
    let mut packets = untranslated();
    packets.push(m1(0x90, 60, 0));
    assert_eq!(down(&packets), packets);
}

#[test]
fn b3_channel_voice_messages_narrow() {
    let packets = [
        [0x4293_3C03, 0xC924_1234], // attribute dropped
        [0x4283_3C00, 0x0000_0000],
        [0x42A3_3C00, 0xFFFF_FFFF],
        [0x42B3_0700, 0x8000_0000],
        [0x42C3_0000, 0x0500_0102], // bank not valid
        [0x42D3_0000, 0xFFFF_FFFF],
        [0x42E3_0000, 0x8000_0000],
    ]
    .map(|w| UmpPacket::read(&w).unwrap().0);
    assert_eq!(
        words(&down(&packets)),
        [
            0x2293_3C64,
            0x2283_3C00,
            0x22A3_3C7F,
            0x22B3_0740,
            0x22C3_0500,
            0x22D3_7F00,
            0x22E3_0040
        ]
    );
}

#[test]
fn b3_quiet_note_on_never_becomes_a_note_off() {
    for velocity in [0, 1, 0x1FF] {
        let on = UmpPacket::midi2_note_on(0, 1, 60, velocity, 0, 0).unwrap();
        assert_eq!(down(&[on]), [m1(0x90, 60, 1)]);
    }
}

#[test]
fn b3_parameters_and_banks_become_controller_sequences() {
    let rpn = down(&[parameter(0x2, 0x0102, 3, 4)]);
    assert_eq!(rpn, ccs(&[(101, 1), (100, 2), (6, 3), (38, 4)]));
    let nrpn = down(&[parameter(0x3, 0x0102, 100, 127)]);
    assert_eq!(nrpn, ccs(&[(99, 1), (98, 2), (6, 100), (38, 127)]));
    let program = UmpPacket::midi2_channel_voice(0, 0xC, 1, 1, 0x0700_0102).unwrap();
    let mut expected = ccs(&[(0, 1), (32, 2)]);
    expected.push(m1(0xC0, 7, 0));
    assert_eq!(down(&[program]), expected);
}

#[test]
fn b3_messages_without_an_equivalent_are_dropped() {
    for opcode in [0x0, 0x1, 0x4, 0x5, 0x6, 0x7, 0xF] {
        let p = UmpPacket::midi2_channel_voice(0, opcode, 1, 0x3C01, 5).unwrap();
        assert!(down(&[p]).is_empty(), "opcode {opcode:#x}");
    }
    for controller in 0..128_u16 {
        let p = UmpPacket::midi2_channel_voice(0, 0xB, 1, controller << 8, 0).unwrap();
        let reserved = [0, 6, 32, 38, 98, 99, 100, 101].contains(&controller);
        assert_eq!(down(&[p]).is_empty(), reserved, "controller {controller}");
    }
}

/// Controllers that the translator holds rather than sends one for one.
fn is_held(controller: u8) -> bool {
    matches!(controller, 0 | 6 | 32 | 38 | 98..=101)
}

proptest! {
    #[test]
    fn b3_single_messages_round_trip(
        group in 0_u8..16, status in 0x80_u8..0xF0, d1 in 0_u8..128, d2 in 0_u8..128,
    ) {
        let opcode = status >> 4;
        prop_assume!(!(opcode == 0xB && is_held(d1)));
        let original = UmpPacket::midi1_channel_voice(group, status, d1, d2).unwrap();
        let expected = match opcode {
            0x9 if d2 == 0 => UmpPacket::midi1_channel_voice(group, status ^ 0x10, d1, 64),
            0xC | 0xD => UmpPacket::midi1_channel_voice(group, status, d1, 0),
            _ => Ok(original),
        };
        prop_assert_eq!(down(&up(&[original])), [expected.unwrap()]);
    }

    #[test]
    fn b3_parameter_and_bank_sequences_round_trip(
        msb in 0_u8..128, lsb in 0_u8..127, value in (0_u8..128, 0_u8..128),
        nrpn in any::<bool>(), program in 0_u8..128,
    ) {
        let select = if nrpn { [99, 98] } else { [101, 100] };
        let mut packets = ccs(&[
            (select[0], msb), (select[1], lsb), (6, value.0), (38, value.1), (0, msb), (32, lsb),
        ]);
        packets.push(m1(0xC0, program, 0));
        prop_assert_eq!(down(&up(&packets)), packets);
    }

    #[test]
    fn b3_any_packet_translates_to_the_other_protocol(w0 in any::<u32>(), w1 in any::<u32>()) {
        let mut t = Midi1ToMidi2Translator::new();
        for mt in [0x2000_0000, 0x4000_0000] {
            let Ok((p, _)) = UmpPacket::read(&[mt | (w0 & 0x0FFF_FFFF), w1]) else { continue };
            let mut count = 0;
            t.translate(p, |q| { count += 1; assert_eq!(q.words()[0] >> 28, 4); });
            assert!(count <= 2);
            count = 0;
            midi2_to_midi1(p, |q| { count += 1; assert_eq!(q.words()[0] >> 28, 2); });
            assert!(count <= 4);
        }
    }
}

#[test]
fn b5_translation_is_allocation_free_and_rt_safe() {
    fn rt<T: RtSafe>(_: &T) {}
    let mut t = Midi1ToMidi2Translator::new();
    rt(&t);
    let mut count = 0;
    no_alloc(|| {
        for status in 0x80..0xF0 {
            for d1 in 0..128 {
                let p = m1(status, d1, 64);
                t.translate(p, |q| midi2_to_midi1(q, |_| count += 1));
            }
        }
        t.reset();
    });
    assert!(count > 5 * 128, "{count}");
}
