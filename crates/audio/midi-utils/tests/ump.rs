// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Tests for work/specs/WP-2.1-09.md: B1 (scaling), B2 (MIDI 1.0 to 2.0), B3 (back),
//! B4 (dispatchers), B5 (RT safety) and B6 (vectors, random input and error codes).

use proptest::prelude::*;
use syrp_error::Diagnostic;
use syrp_midi::{SysExStatus, UmpPacket};
use syrp_midi_utils::MidiRpnGenerator;
use syrp_midi_utils::ump::{
    BytestreamToUmpDispatcher, Midi1ToMidi2Translator, MidiProtocol, ToBytestreamDispatcher,
    U32ToUmpDispatcher, UmpError, midi2_to_midi1, scale_down, scale_up,
};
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

/// Feeds bytes and returns the packets' words.
fn feed(d: &mut BytestreamToUmpDispatcher, bytes: &[u8]) -> Vec<u32> {
    let mut out = Vec::new();
    d.dispatch(bytes, 0.0, &mut |p: UmpPacket, _: f64| {
        out.extend(p.words())
    });
    out
}

fn from_bytes(protocol: MidiProtocol, capacity: usize) -> BytestreamToUmpDispatcher {
    BytestreamToUmpDispatcher::new(0, protocol, capacity).unwrap()
}

/// Feeds packets and returns the (group, message) pairs.
fn to_bytes(d: &mut ToBytestreamDispatcher, packets: &[UmpPacket]) -> Vec<(u8, Vec<u8>)> {
    let mut out = Vec::new();
    for p in packets {
        d.dispatch(*p, 0.0, &mut |g: u8, b: &[u8], _: f64| {
            out.push((g, b.to_vec()))
        });
    }
    out
}

fn sysex(group: u8, status: SysExStatus, data: &[u8]) -> UmpPacket {
    UmpPacket::sysex7(group, status, data).unwrap()
}

#[test]
fn b4_bytes_become_packets_of_either_protocol() {
    let bytes = [0x90, 60, 100, 62, 0, 0xF8, 0xC1, 5, 0xF2, 1, 2];
    let midi1 = [
        0x2090_3C64,
        0x2090_3E00,
        0x10F8_0000,
        0x20C1_0500,
        0x10F2_0102,
    ];
    assert_eq!(feed(&mut from_bytes(MidiProtocol::Midi1, 0), &bytes), midi1);
    let midi2 = [
        [0x4090_3C00, 0xC924_0000].as_slice(),
        &[0x4080_3E00, 0x8000_0000],
        &[0x10F8_0000],
        &[0x40C1_0000, 0x0500_0000],
        &[0x10F2_0102],
    ];
    let mut d = from_bytes(MidiProtocol::Midi2, 0);
    assert_eq!(feed(&mut d, &bytes), midi2.concat());
    // Translation state survives between calls and reset clears it.
    assert!(feed(&mut d, &[0xB0, 0, 1]).is_empty());
    d.reset();
    assert_eq!(feed(&mut d, &[0xC0, 3]), [0x40C0_0000, 0x0300_0000]);
}

#[test]
fn b4_sysex_is_sent_whole_when_it_ends() {
    let mut d = BytestreamToUmpDispatcher::new(3, MidiProtocol::Midi1, 13).unwrap();
    let start = [0xF0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0xF8, 10, 11, 12];
    assert_eq!(feed(&mut d, &start), [0x13F8_0000]); // only the clock
    assert_eq!(
        feed(&mut d, &[13, 0xF7]),
        [
            0x3316_0102,
            0x0304_0506,
            0x3326_0708,
            0x090A_0B0C,
            0x3331_0D00,
            0
        ]
    );
    assert_eq!(feed(&mut d, &[0xF0, 0xF7]), [0x3300_0000, 0]);
    // A new status ends an open SysEx.
    assert_eq!(
        feed(&mut d, &[0xF0, 1, 0xF6]),
        [0x3301_0100, 0, 0x13F6_0000]
    );
}

#[test]
fn b4_oversized_sysex_from_bytes_is_dropped_and_counted() {
    let mut d = from_bytes(MidiProtocol::Midi1, 12);
    let message = |n: u8| [&[0xF0], &(0..n).collect::<Vec<u8>>()[..], &[0xF7]].concat();
    assert!(feed(&mut d, &message(13)).is_empty());
    assert!(feed(&mut d, &message(100)).is_empty());
    assert_eq!(d.dropped_sysex(), 2);
    assert_eq!(feed(&mut d, &message(12)).len(), 4); // exactly the capacity fits
    // An abandoned oversized message is forgotten, not counted.
    feed(&mut d, &message(100)[..50]);
    d.reset();
    assert_eq!(feed(&mut d, &message(1)).len(), 2);
    assert_eq!(d.dropped_sysex(), 2);
}

#[test]
fn b4_timestamps_are_those_of_the_completing_call() {
    let mut out = Vec::new();
    let mut d = from_bytes(MidiProtocol::Midi1, 8);
    for (bytes, time) in [
        (&[0xF0, 1][..], 1.0),
        (&[2, 0xF7, 0x90, 60], 2.0),
        (&[1], 3.0),
    ] {
        d.dispatch(bytes, time, &mut |_: UmpPacket, t: f64| out.push(t));
    }
    assert_eq!(out, [2.0, 3.0]);
}

#[test]
fn b4_words_are_reassembled_across_any_split() {
    let packets = {
        let mut all = untranslated();
        all.push(UmpPacket::read(&[0xB000_0000, 1, 2]).unwrap().0);
        all.push(parameter(0x2, 1, 2, 3));
        all
    };
    let stream = words(&packets);
    for size in 1..=stream.len() {
        let mut d = U32ToUmpDispatcher::new();
        let mut out = Vec::new();
        for chunk in stream.chunks(size) {
            d.dispatch(chunk, 0.0, &mut |p: UmpPacket, _: f64| out.push(p));
        }
        assert_eq!(out, packets, "chunks of {size}");
        assert_eq!(d.malformed_packets(), 0);
    }
}

#[test]
fn b4_malformed_words_are_skipped_whole() {
    let stream = [
        0x2090_FF00, // data byte above 0x7F
        0x3007_0000,
        0x20C0_0100, // seven SysEx bytes; the second word is not a packet
        0x10F7_0000, // not a System status
        0x20C0_0500,
    ];
    let mut d = U32ToUmpDispatcher::new();
    let mut out = Vec::new();
    d.dispatch(&stream, 0.0, &mut |p: UmpPacket, _: f64| out.push(p));
    assert_eq!(out, [m1(0xC0, 5, 0)]);
    assert_eq!(d.malformed_packets(), 3);
}

#[test]
fn b4_packets_become_midi1_messages() {
    let packets = [
        UmpPacket::system(1, 0xF8, 0, 0).unwrap(),
        UmpPacket::system(1, 0xF3, 9, 0).unwrap(),
        m1(0xD2, 9, 0),
        UmpPacket::midi2_note_on(0, 1, 60, 0, 0, 0).unwrap(),
        parameter(0x3, 0x0102, 3, 4),
        UmpPacket::noop(),
        UmpPacket::midi2_channel_voice(0, 0x6, 1, 0x3C00, 0).unwrap(),
    ];
    let mut d = ToBytestreamDispatcher::new(0).unwrap();
    let expected: [(u8, &[u8]); 8] = [
        (1, &[0xF8]),
        (1, &[0xF3, 9]),
        (0, &[0xD2, 9]),
        (0, &[0x90, 60, 1]),
        (0, &[0xB0, 99, 1]),
        (0, &[0xB0, 98, 2]),
        (0, &[0xB0, 6, 3]),
        (0, &[0xB0, 38, 4]),
    ];
    let out = to_bytes(&mut d, &packets);
    assert_eq!(out, expected.map(|(g, b)| (g, b.to_vec())));
}

#[test]
fn b4_sysex7_is_reassembled_per_group() {
    use SysExStatus::{Complete, Continue, End, Start};
    let mut d = ToBytestreamDispatcher::new(16).unwrap();
    let out = to_bytes(
        &mut d,
        &[
            sysex(0, Start, &[1, 2]),
            sysex(5, Start, &[9]),
            UmpPacket::system(0, 0xFE, 0, 0).unwrap(),
            UmpPacket::noop(),
            sysex(0, Continue, &[]),
            sysex(5, End, &[]),
            sysex(0, End, &[3]),
            sysex(0, Complete, &[4]),
            sysex(0, Continue, &[5]), // no Start
            sysex(0, End, &[6]),
        ],
    );
    let expected: [(u8, &[u8]); 4] = [
        (0, &[0xFE]),
        (5, &[0xF0, 9, 0xF7]),
        (0, &[0xF0, 1, 2, 3, 0xF7]),
        (0, &[0xF0, 4, 0xF7]),
    ];
    assert_eq!(out, expected.map(|(g, b)| (g, b.to_vec())));
}

#[test]
fn b4_other_messages_in_the_group_end_a_sysex() {
    let mut d = ToBytestreamDispatcher::new(16).unwrap();
    let start = sysex(0, SysExStatus::Start, &[1]);
    let closed = (0, vec![0xF0, 1, 0xF7]);
    let note = (0, vec![0x90, 60, 64]);
    let on = UmpPacket::midi2_note_on(0, 1, 60, 0x8000, 0, 0).unwrap();
    let out = to_bytes(&mut d, &[start, m1(0x90, 60, 64), start, on, start, start]);
    let expected = [&closed, &note, &closed, &note, &closed].map(Clone::clone);
    assert_eq!(out, expected);
    let other_group = UmpPacket::system(1, 0xF6, 0, 0).unwrap();
    assert_eq!(to_bytes(&mut d, &[other_group]), [(1, vec![0xF6])]);
    let tune = UmpPacket::system(0, 0xF6, 0, 0).unwrap();
    assert_eq!(to_bytes(&mut d, &[tune]), [closed, (0, vec![0xF6])]);
}

#[test]
fn b4_oversized_sysex7_is_dropped_and_counted_once() {
    use SysExStatus::{Continue, End, Start};
    let mut d = ToBytestreamDispatcher::new(4).unwrap();
    let long = [
        sysex(0, Start, &[1, 2, 3]),
        sysex(0, Continue, &[4, 5]),
        sysex(0, End, &[6]),
    ];
    assert!(to_bytes(&mut d, &long).is_empty());
    assert_eq!(d.dropped_sysex(), 1);
    // An interrupted one is counted too, and the interrupting packet still arrives.
    assert_eq!(
        to_bytes(&mut d, &[long[0], long[1], m1(0xC0, 1, 0)]).len(),
        1
    );
    assert_eq!(d.dropped_sysex(), 2);
    let fits = [sysex(0, Start, &[1, 2, 3]), sysex(0, End, &[4])];
    assert_eq!(to_bytes(&mut d, &fits), [(0, vec![0xF0, 1, 2, 3, 4, 0xF7])]);
}

#[test]
fn b5_dispatchers_are_allocation_free_and_rt_safe() {
    fn rt<T: RtSafe>(_: &T) {}
    let mut bytes_in = from_bytes(MidiProtocol::Midi2, 32);
    let mut words_in = U32ToUmpDispatcher::new();
    let mut bytes_out = ToBytestreamDispatcher::new(32).unwrap();
    rt(&bytes_in);
    rt(&words_in);
    rt(&bytes_out);
    let mut stream = vec![0x90, 60, 100, 0xB0, 0, 1, 0xC0, 5, 0xF0];
    stream.extend([1; 32]);
    stream.extend([0xF7, 0xF0]);
    stream.extend([1; 40]);
    stream.push(0xF7);
    let mut count = 0;
    no_alloc(|| {
        bytes_in.dispatch(&stream, 0.0, &mut |p: UmpPacket, t: f64| {
            words_in.dispatch(p.words(), t, &mut |q: UmpPacket, t: f64| {
                bytes_out.dispatch(q, t, &mut |_: u8, b: &[u8], _: f64| count += b.len());
            });
        });
        bytes_in.reset();
        words_in.reset();
        bytes_out.reset();
    });
    // Note on, two bank bytes messages, program change and the SysEx that fits.
    assert_eq!((count, bytes_in.dropped_sysex()), (3 + 3 + 3 + 2 + 34, 1));
}

#[test]
fn b6_errors_are_catalogued() {
    let catalogue = [
        include_str!("../../../../errors/ump.toml"),
        include_str!("../../../../errors/midi.toml"),
    ];
    for error in [UmpError::OutOfMemory, UmpError::GroupOutOfRange] {
        let entry = format!("code = \"{}\"", error.code().as_str());
        assert!(
            catalogue
                .iter()
                .any(|c| c.lines().any(|l| l.trim() == entry))
        );
        assert!(!error.to_string().is_empty());
    }
    let huge = BytestreamToUmpDispatcher::new(0, MidiProtocol::Midi1, usize::MAX - 2);
    assert_eq!(huge.unwrap_err(), UmpError::OutOfMemory);
    assert_eq!(
        ToBytestreamDispatcher::new(usize::MAX / 16).unwrap_err(),
        UmpError::OutOfMemory
    );
}

/// The scenario files hold well-formed inputs and no expected outputs.
#[test]
fn b6_parity_scenarios_are_inputs_only() {
    let files = [
        include_str!("../../../../parity/scenarios/midi/ump/midi1_to_midi2.json"),
        include_str!("../../../../parity/scenarios/midi/ump/midi2_to_midi1.json"),
        include_str!("../../../../parity/scenarios/midi/ump/bytestream_to_ump.json"),
        include_str!("../../../../parity/scenarios/midi/ump/ump_to_bytestream.json"),
    ];
    for text in files {
        assert!(!text.contains("expected"));
        let mut d = U32ToUmpDispatcher::new();
        let mut packets = 0;
        for token in text.split('"').filter(|t| t.len() == 8) {
            if let Ok(word) = u32::from_str_radix(token, 16) {
                d.dispatch(&[word], 0.0, &mut |_: UmpPacket, _: f64| packets += 1);
            }
        }
        assert_eq!(d.malformed_packets(), 0);
        assert!(packets > 0 || text.contains("\"bytes\""));
    }
}

proptest! {
    #[test]
    fn b6_random_bytes_never_panic_and_come_back(
        bytes in proptest::collection::vec(any::<u8>(), 0..300),
        split in 1_usize..40, capacity in 0_usize..40,
    ) {
        let mut whole = from_bytes(MidiProtocol::Midi1, capacity);
        let mut parts = from_bytes(MidiProtocol::Midi1, capacity);
        let mut translated = from_bytes(MidiProtocol::Midi2, capacity);
        let expected = feed(&mut whole, &bytes);
        let chunked: Vec<u32> = bytes.chunks(split).flat_map(|c| feed(&mut parts, c)).collect();
        prop_assert_eq!(&chunked, &expected);
        prop_assert_eq!(parts.dropped_sysex(), whole.dropped_sysex());
        feed(&mut translated, &bytes);

        // Packets to bytes and back to packets is the identity, and nothing is dropped.
        let mut back = ToBytestreamDispatcher::new(capacity).unwrap();
        let mut packets = Vec::new();
        U32ToUmpDispatcher::new()
            .dispatch(&expected, 0.0, &mut |p: UmpPacket, _: f64| packets.push(p));
        let stream: Vec<u8> = to_bytes(&mut back, &packets).into_iter().flat_map(|m| m.1).collect();
        prop_assert_eq!(back.dropped_sysex(), 0);
        prop_assert_eq!(feed(&mut from_bytes(MidiProtocol::Midi1, capacity), &stream), expected);
    }

    #[test]
    fn b6_random_words_never_panic(
        stream in proptest::collection::vec(any::<u32>(), 0..200), capacity in 0_usize..20,
    ) {
        let mut d = U32ToUmpDispatcher::new();
        let mut out = ToBytestreamDispatcher::new(capacity).unwrap();
        d.dispatch(&stream, 0.0, &mut |p: UmpPacket, t: f64| {
            out.dispatch(p, t, &mut |g: u8, b: &[u8], _: f64| {
                assert!(g < 16 && b[0] >= 0x80);
                let end = b.len() - usize::from(b[0] == 0xF0);
                assert!(b[1..end].iter().all(|x| *x < 0x80));
            });
        });
    }
}
