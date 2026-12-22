// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1: the OS-neutral conversions and errors.

use proptest::prelude::*;
use syrp_device_api::DeviceError;
use syrp_error::Diagnostic;
use syrp_midi::{MidiData, MidiMessage, SysExStatus, UmpPacket};
use syrp_midi_coremidi::{CoreMidiError, HostClock, MAX_SYSEX_BYTES, UmpDecoder, encode_message};

fn words(message: &MidiMessage) -> Vec<u32> {
    let mut words = Vec::new();
    encode_message(message, |p| words.extend_from_slice(p.words())).unwrap();
    words
}

fn sysex7(status: SysExStatus, data: &[u8]) -> Vec<u32> {
    UmpPacket::sysex7(0, status, data).unwrap().words().to_vec()
}

/// Feeds each chunk with its index as the time; returns what came out and the first error.
fn decode(chunks: &[&[u32]]) -> (Vec<MidiMessage>, Result<(), CoreMidiError>) {
    let (mut decoder, mut out, mut result) = (UmpDecoder::new(), Vec::new(), Ok(()));
    for (time, chunk) in chunks.iter().enumerate() {
        result = result.and(decoder.feed(chunk, time as f64, |m| out.push(m.clone())));
    }
    (out, result)
}

fn message() -> impl Strategy<Value = MidiMessage> {
    let d7 = || 0_u8..128;
    prop_oneof![
        (0x80_u8..0xC0, d7(), d7()).prop_map(|(s, a, b)| vec![s, a, b]),
        (0xC0_u8..0xE0, d7()).prop_map(|(s, a)| vec![s, a]),
        (0xE0_u8..0xF0, d7(), d7()).prop_map(|(s, a, b)| vec![s, a, b]),
        (prop::sample::select(vec![0xF1_u8, 0xF3]), d7()).prop_map(|(s, a)| vec![s, a]),
        (d7(), d7()).prop_map(|(a, b)| vec![0xF2, a, b]),
        prop::sample::select(vec![0xF6_u8, 0xF8, 0xFA, 0xFB, 0xFC, 0xFE, 0xFF])
            .prop_map(|s| vec![s]),
        prop::collection::vec(d7(), 0..60).prop_map(|d| [vec![0xF0], d, vec![0xF7]].concat()),
    ]
    .prop_map(|bytes| MidiMessage::from_bytes(&bytes).unwrap())
}

proptest! {
    #[test]
    fn b1_random_sequences_round_trip_in_any_packing(
        messages in prop::collection::vec(message(), 0..20),
        cuts in prop::collection::vec(any::<bool>(), 200),
    ) {
        // Cut between Universal MIDI Packets wherever `cuts` says to.
        let mut chunks = vec![Vec::new()];
        let mut cuts = cuts.into_iter().cycle();
        for m in &messages {
            encode_message(m, |p| {
                if cuts.next().unwrap() { chunks.push(Vec::new()); }
                chunks.last_mut().unwrap().extend_from_slice(p.words());
            }).unwrap();
        }
        let chunks: Vec<&[u32]> = chunks.iter().map(Vec::as_slice).collect();
        let (out, result) = decode(&chunks);
        prop_assert_eq!(result, Ok(()));
        prop_assert!(out.iter().map(MidiMessage::bytes).eq(messages.iter().map(MidiMessage::bytes)));
        prop_assert!(out.is_sorted_by_key(MidiMessage::timestamp));
    }

    #[test]
    fn b1_random_words_never_panic(chunks in prop::collection::vec(prop::collection::vec(any::<u32>(), 0..8), 0..20)) {
        let mut decoder = UmpDecoder::new();
        for chunk in &chunks {
            if let Err(e) = decoder.feed(chunk, 0.0, |_| {}) {
                prop_assert!(e.code().as_str().starts_with("SYRP-DEVICE-07"));
            }
        }
    }
}

#[test]
fn b1_sysex_splits_and_reassembles_at_every_length() {
    for len in 0..=40_u8 {
        let sent = MidiMessage::sysex(&(0..len).collect::<Vec<_>>()).unwrap();
        let words = words(&sent);
        assert_eq!(words.len(), 2 * usize::from(len).div_ceil(6).max(1));
        for cut in (0..=words.len()).step_by(2) {
            let (out, result) = decode(&[&words[..cut], &words[cut..]]);
            assert_eq!((out.len(), result), (1, Ok(())));
            assert_eq!(out[0].bytes(), sent.bytes());
            // Whole when its last packet arrives.
            assert_eq!(out[0].timestamp(), f64::from(u8::from(cut < words.len())));
        }
    }
}

#[test]
fn b1_groups_and_real_time_messages_interleave_with_sysex() {
    let mut list = sysex7(SysExStatus::Start, &[1]);
    let other = UmpPacket::sysex7(5, SysExStatus::Start, &[9]).unwrap();
    list.extend_from_slice(other.words());
    list.extend_from_slice(UmpPacket::system(0, 0xF8, 0, 0).unwrap().words());
    list.extend(sysex7(SysExStatus::End, &[2]));
    let other = UmpPacket::sysex7(5, SysExStatus::End, &[8]).unwrap();
    list.extend_from_slice(other.words());
    let (out, result) = decode(&[&list]);
    assert_eq!(result, Ok(()));
    let bytes: Vec<_> = out.iter().map(MidiMessage::bytes).collect();
    let expected: [&[u8]; 3] = [&[0xF8], &[0xF0, 1, 2, 0xF7], &[0xF0, 9, 8, 0xF7]];
    assert_eq!(bytes, expected);
}

#[test]
fn b1_packets_without_a_midi_1_form_are_skipped() {
    let midi2 = UmpPacket::midi2_note_on(0, 1, 60, 0xFFFF, 0, 0).unwrap();
    let mut list = [midi2.words(), UmpPacket::noop().words()].concat();
    list.push(0x2090_3C64);
    let (out, result) = decode(&[&list]);
    assert_eq!((out.len(), result), (1, Ok(())));
}

#[test]
fn b1_malformed_words_give_an_error_and_decoding_goes_on() {
    // A note number above 127, then a good note.
    let (out, result) = decode(&[&[0x2090_8040, 0x2090_3C64]]);
    assert_eq!((out.len(), result), (1, Err(CoreMidiError::MalformedUmp)));
    // A cut-short packet also drops the SysEx it may have belonged to.
    let start = sysex7(SysExStatus::Start, &[1]);
    let end = sysex7(SysExStatus::End, &[2]);
    let (out, result) = decode(&[&start, &end[..1], &end]);
    assert_eq!((out.len(), result), (0, Err(CoreMidiError::MalformedUmp)));
}

#[test]
fn b1_sysex_out_of_sequence_is_an_error() {
    let start = sysex7(SysExStatus::Start, &[1]);
    let end = sysex7(SysExStatus::End, &[2]);
    let sequence = Err(CoreMidiError::SysExSequence);
    let (out, result) = decode(&[&end]);
    assert_eq!((out.len(), result), (0, sequence));
    let (out, result) = decode(&[&start, &start, &end]);
    assert_eq!((out.len(), result), (1, sequence));
    assert_eq!(out[0].bytes(), [0xF0, 1, 2, 0xF7]);
}

#[test]
fn b1_an_endless_sysex_is_cut_off() {
    let mut decoder = UmpDecoder::new();
    let full = sysex7(SysExStatus::Continue, &[0; 6]).repeat(1024);
    let start = sysex7(SysExStatus::Start, &[0]);
    decoder.feed(&start, 0.0, |_| {}).unwrap();
    let error =
        (0..=MAX_SYSEX_BYTES / (6 * 1024)).find_map(|_| decoder.feed(&full, 0.0, |_| {}).err());
    assert_eq!(error, Some(CoreMidiError::SysExTooLong));
}

#[test]
fn b1_unsendable_messages_are_refused() {
    let meta = MidiMessage::meta(0x2F, &[]).unwrap();
    let mut emitted = 0;
    let result = encode_message(&meta, |_| emitted += 1);
    assert_eq!((result, emitted), (Err(CoreMidiError::NotSendable), 0));
    if let Ok(undefined) = MidiMessage::from_bytes(&[0xF4]) {
        let result = encode_message(&undefined, |_| {});
        assert_eq!(result, Err(CoreMidiError::NotSendable));
    }
}

#[test]
fn b1_host_time_converts_both_ways() {
    for (numer, denom) in [(1, 1), (125, 3)] {
        let clock = HostClock::new(numer, denom).unwrap();
        for seconds in [0.0, 0.001, 1.0, 86_400.5, 1e7] {
            assert!((clock.seconds(clock.ticks(seconds)) - seconds).abs() < 1e-6);
        }
        assert_eq!(clock.ticks(f64::NAN), 0);
        assert!(clock.seconds(u64::MAX).is_finite());
    }
    assert!(HostClock::new(0, 1).is_none());
}

#[test]
fn b1_errors_carry_a_catalogued_code_and_the_status() {
    let status = -10834;
    let all = [
        (CoreMidiError::ClientCreate { status }, DeviceError::NotOpen),
        (CoreMidiError::PortCreate { status }, DeviceError::NotOpen),
        (CoreMidiError::Connect { status }, DeviceError::Disconnected),
        (CoreMidiError::Send { status }, DeviceError::Disconnected),
        (CoreMidiError::MalformedUmp, DeviceError::UnsupportedSetup),
        (CoreMidiError::SysExSequence, DeviceError::UnsupportedSetup),
        (CoreMidiError::SysExTooLong, DeviceError::UnsupportedSetup),
        (CoreMidiError::NotSendable, DeviceError::UnsupportedSetup),
        (
            CoreMidiError::EndpointCreate { status },
            DeviceError::NotOpen,
        ),
        (CoreMidiError::UmpUnsupported, DeviceError::UnsupportedSetup),
        (
            CoreMidiError::InvalidUmpDetails,
            DeviceError::UnsupportedSetup,
        ),
    ];
    let catalogue = include_str!("../../../../errors/device.toml");
    for (i, (error, nearest)) in all.into_iter().enumerate() {
        let has_status = i < 4 || i == 8;
        let code = format!("SYRP-DEVICE-07{i:02}");
        assert_eq!(error.code().as_str(), code);
        assert!(catalogue.contains(&format!("code = \"{code}\"")));
        assert_eq!(DeviceError::from(error), nearest);
        assert_eq!(error.os_status(), has_status.then_some(status));
        assert_eq!(error.to_string().contains("-10834"), has_status);
    }
    let gone = CoreMidiError::Device(DeviceError::Disconnected);
    assert_eq!(gone.code(), DeviceError::Disconnected.code());
    assert_eq!(gone.to_string(), DeviceError::Disconnected.to_string());
    assert_eq!(DeviceError::from(gone), DeviceError::Disconnected);
}
