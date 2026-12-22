// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1 and B3: UMP conversion and the port model of Windows MIDI Services, on every OS.

use proptest::prelude::*;
use syrp_device_api::DeviceError;
use syrp_midi::{MidiData, MidiMessage, UmpPacket};

use super::core::any_message;
use crate::WindowsMidiError;
use crate::driver::Direction;
use crate::endpoints::{Block, BlockDirection, Endpoint, group_ports};
use crate::ump::{GroupReceiver, message_to_packets};

fn words(message: &MidiMessage, group: u8) -> Vec<u32> {
    let mut words = Vec::new();
    message_to_packets(message, group, |p| words.extend_from_slice(p.words())).unwrap();
    words
}

fn receive(receiver: &mut GroupReceiver, words: &[u32], seconds: f64) -> Vec<MidiMessage> {
    let mut out = Vec::new();
    receiver.feed(words, seconds, |m| out.push(m));
    out
}

#[test]
fn b1_messages_become_packets_on_their_group() {
    let note = MidiMessage::note_on(2, 60, 100).unwrap();
    assert_eq!(words(&note, 3), [0x2391_3C64]);
    let sysex = MidiMessage::sysex(&[1, 2, 3, 4, 5, 6, 7]).unwrap();
    let want = [0x3F16_0102, 0x0304_0506, 0x3F31_0700, 0];
    assert_eq!(words(&sysex, 15), want);
    let meta = MidiMessage::meta(0x2F, &[]).unwrap();
    let error = message_to_packets(&meta, 0, |_| {}).unwrap_err();
    assert_eq!(DeviceError::from(error), DeviceError::UnsupportedSetup);
    let error = message_to_packets(&note, 16, |_| {}).unwrap_err();
    assert_eq!(error, WindowsMidiError::PortNotFound);
}

#[test]
fn b1_a_group_receiver_ignores_other_groups_and_forms() {
    let mut receiver = GroupReceiver::new(1);
    let sysex = words(&MidiMessage::sysex(&[7; 20]).unwrap(), 1);
    let (first, rest) = sysex.split_at(2);
    let mut stream = first.to_vec();
    // Another group's channel message does not end this group's SysEx, nor does the clock.
    stream.extend(words(&MidiMessage::note_on(1, 1, 1).unwrap(), 0));
    stream.extend(words(&MidiMessage::from_bytes(&[0xF8]).unwrap(), 1));
    let midi2 = UmpPacket::midi2_note_on(1, 1, 60, 0xFFFF, 0, 0).unwrap();
    stream.extend_from_slice(midi2.words());
    let got = receive(&mut receiver, &stream, 1.0);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].bytes(), [0xF8]);
    let got = receive(&mut receiver, rest, 2.0);
    assert_eq!(got[0].sysex_data(), Some(&[7; 20][..]));
    assert_eq!(got[0].timestamp(), 1.0, "the time of the first packet");
}

#[test]
fn b1_a_malformed_packet_ends_the_buffer() {
    let mut receiver = GroupReceiver::new(0);
    let clock = words(&MidiMessage::from_bytes(&[0xF8]).unwrap(), 0);
    // A Data 64 packet with its second word missing.
    let got = receive(&mut receiver, &[clock[0], 0x3016_0102], 0.0);
    assert_eq!(got.len(), 1);
    let end = [0x3031_0700, 0];
    assert!(
        receive(&mut receiver, &end, 0.0).is_empty(),
        "no SysEx is open"
    );
}

fn block(name: &str, direction: BlockDirection, first_group: u8, group_count: u8) -> Block {
    Block {
        name: name.into(),
        direction,
        first_group,
        group_count,
        active: true,
    }
}

fn endpoint(function_blocks: Vec<Block>, terminal_blocks: Vec<Block>) -> Endpoint {
    Endpoint {
        id: "ep".into(),
        name: "Synth".into(),
        function_blocks,
        terminal_blocks,
    }
}

fn listed(direction: Direction, endpoint: &Endpoint) -> Vec<(String, String)> {
    let ports = group_ports(direction, std::slice::from_ref(endpoint));
    let text = |p: &crate::endpoints::GroupPort| (p.info.id().to_string(), p.info.name().into());
    ports.iter().map(text).collect()
}

#[test]
fn b3_a_port_is_an_endpoint_a_group_and_a_direction() {
    let e = endpoint(
        vec![],
        vec![
            block("Keys", BlockDirection::Output, 0, 1),
            block("", BlockDirection::Both, 4, 2),
            block("Out", BlockDirection::Input, 0, 1),
        ],
    );
    let pair = |id: &str, name: &str| (id.to_owned(), name.to_owned());
    let inputs = [
        pair("wms-in:ep|0", "Synth (Group 1, Keys)"),
        pair("wms-in:ep|4", "Synth (Group 5)"),
        pair("wms-in:ep|5", "Synth (Group 6)"),
    ];
    assert_eq!(listed(Direction::Input, &e), inputs);
    let outputs = [
        pair("wms-out:ep|0", "Synth (Group 1, Out)"),
        pair("wms-out:ep|4", "Synth (Group 5)"),
        pair("wms-out:ep|5", "Synth (Group 6)"),
    ];
    assert_eq!(listed(Direction::Output, &e), outputs);
}

#[test]
fn b3_function_blocks_replace_terminal_blocks() {
    let terminal = vec![block("Old", BlockDirection::Both, 0, 16)];
    let mut e = endpoint(vec![block("New", BlockDirection::Both, 2, 1)], terminal);
    let ids = |e: &Endpoint| listed(Direction::Input, e).into_iter().map(|(id, _)| id);
    assert_eq!(ids(&e).collect::<Vec<_>>(), ["wms-in:ep|2"]);
    // An inactive block gives no ports, but still means the terminal blocks are not used.
    e.function_blocks[0].active = false;
    assert_eq!(ids(&e).count(), 0);
    // Groups past the last, and blocks that overlap, are listed once at most.
    e.function_blocks = vec![
        block("A", BlockDirection::Both, 14, 255),
        block("B", BlockDirection::Both, 15, 1),
    ];
    assert_eq!(
        ids(&e).collect::<Vec<_>>(),
        ["wms-in:ep|14", "wms-in:ep|15"]
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn b1_random_sequences_survive_ump(
        messages in proptest::collection::vec(any_message(), 0..40),
        group in 0..16_u8,
        size in 1..12_usize,
    ) {
        let stream: Vec<u32> = messages.iter().flat_map(|m| words(m, group)).collect();
        let mut receiver = GroupReceiver::new(group);
        let mut got = Vec::new();
        // The service may hand over any number of whole packets at a time.
        let mut rest = &stream[..];
        while !rest.is_empty() {
            let before = rest;
            for _ in 0..size {
                if !rest.is_empty() {
                    rest = UmpPacket::read(rest).unwrap().1;
                }
            }
            let taken = &before[..before.len() - rest.len()];
            receiver.feed(taken, 0.0, |m| got.push(m.bytes().to_vec()));
        }
        let want: Vec<Vec<u8>> = messages.iter().map(|m| m.bytes().to_vec()).collect();
        prop_assert_eq!(got, want);
    }

    #[test]
    fn b1_random_words_never_panic(words in proptest::collection::vec(any::<u32>(), 0..40)) {
        GroupReceiver::new(0).feed(&words, 0.0, |_| {});
    }
}
