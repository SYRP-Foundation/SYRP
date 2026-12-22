// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B4 without a kernel: reading packets, checking details, ids.

use proptest::prelude::*;
use syrp_midi::{SysExStatus, UmpPacket};

use crate::AlsaMidiError as E;
use crate::ports::ump_device_id;
use crate::ump::PacketReader;
use crate::{UmpDeviceIdentity, UmpEndpointDetails, UmpFunctionBlock};

/// Packets of one, two and four words, and one of each reserved size.
pub(super) fn packets() -> Vec<UmpPacket> {
    let reserved = |words: &[u32]| UmpPacket::read(words).unwrap().0;
    vec![
        UmpPacket::noop(),
        UmpPacket::system(0, 0xF8, 0, 0).unwrap(),
        UmpPacket::midi1_channel_voice(0, 0x90, 60, 100).unwrap(),
        UmpPacket::sysex7(0, SysExStatus::Complete, &[1, 2, 3]).unwrap(),
        UmpPacket::midi2_note_on(0, 1, 60, 0xC123, 3, 0x4567).unwrap(),
        UmpPacket::midi2_channel_voice(0, 0xB, 16, 0x0700, 0xDEAD_BEEF).unwrap(),
        UmpPacket::sysex8(0, SysExStatus::Complete, 1, &[0xFF; 13]).unwrap(),
        UmpPacket::flex_data(0, 0, 1, 1, 0, 0, [1, 2, 3]).unwrap(),
        reserved(&[0x6000_0001]),
        reserved(&[0xB000_0001, 2, 3]),
    ]
}

proptest! {
    #[test]
    fn b4_packets_survive_any_cutting(
        picks in prop::collection::vec(0..10_usize, 0..30),
        cuts in prop::collection::vec(1..7_usize, 1..20),
    ) {
        let sent: Vec<_> = picks.iter().map(|i| packets()[*i]).collect();
        let words: Vec<u32> = sent.iter().flat_map(|p| p.words().to_vec()).collect();
        let (mut reader, mut got, mut rest) = (PacketReader::default(), Vec::new(), &words[..]);
        for cut in cuts.iter().cycle() {
            let (chunk, tail) = rest.split_at((*cut).min(rest.len()));
            prop_assert_eq!(reader.feed(chunk, |p| got.push(*p)), Ok(()));
            rest = tail;
            if rest.is_empty() { break; }
        }
        prop_assert_eq!(got, sent);
    }

    #[test]
    fn b4_random_words_never_panic(words in prop::collection::vec(any::<u32>(), 0..200)) {
        let _ = PacketReader::default().feed(&words, |_| {});
    }
}

#[test]
fn b4_a_malformed_packet_is_dropped_and_reported() {
    let good = packets()[4];
    // A MIDI 1.0 note above 127, between two good packets.
    let words = [good.words(), &[0x2090_FF00], good.words()].concat();
    let mut got = Vec::new();
    let result = PacketReader::default().feed(&words, |p| got.push(*p));
    assert_eq!((result, got), (Err(E::MalformedUmp), vec![good, good]));
}

#[test]
fn b4_details_are_checked() {
    let new = UmpEndpointDetails::new;
    let block = |first, count| UmpFunctionBlock::new("B", first, count);
    let identity = |family, revision| UmpDeviceIdentity::new([0x7D, 0, 0], family, 0, revision);
    let long = "x".repeat(99);
    assert_eq!(
        new().with_function_block(block(15, 1)).validate("Synth"),
        Ok(())
    );
    let too_many = (0..33).fold(new(), |d, _| d.with_function_block(block(0, 1)));
    for (details, name) in [
        (new(), ""),
        (new(), long.as_str()),
        (new(), "a\0b"),
        (new().with_product_instance_id("x".repeat(43)), "S"),
        (new().with_product_instance_id("é"), "S"),
        (new().with_identity(identity(1 << 14, [0; 4])), "S"),
        (new().with_identity(identity(0, [0x80, 0, 0, 0])), "S"),
        (new().with_function_block(block(0, 0)), "S"),
        (new().with_function_block(block(9, 8)), "S"),
        (new().with_function_block(block(255, 1)), "S"),
        (
            new().with_function_block(UmpFunctionBlock::new("x\0", 0, 1)),
            "S",
        ),
        (
            new()
                .with_static_blocks(true)
                .with_function_block(block(0, 1).with_active(false)),
            "S",
        ),
        (too_many, "S"),
    ] {
        assert_eq!(
            details.validate(name),
            Err(E::InvalidUmpDetails),
            "{details:?}"
        );
    }
}

#[test]
fn b4_endpoint_ids_come_from_name_and_serial_syrp_choice() {
    assert_eq!(
        ump_device_id("Synth", "SN/1", 1).as_str(),
        "alsa-ump:Synth/SN%2F1"
    );
    assert_eq!(ump_device_id("Synth", "", 2).as_str(), "alsa-ump:Synth/#2");
}
