// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1: event conversion and errors.

use proptest::prelude::*;
use syrp_device_api::DeviceError;
use syrp_error::Diagnostic;
use syrp_midi::{MidiData, MidiMessage};

use super::{Event, KEYS, OTHER, control, events, sysex};
use crate::AlsaMidiError as E;
use crate::event::{Addr, Decoder, MAX_SYSEX_BYTES, SYSEX_CHUNK, SeqEvent, kind};

/// Decodes events, each with its index as the time; returns what came out and every result.
fn decode(events: &[(Addr, Event)]) -> (Vec<Vec<u8>>, Vec<Result<(), E>>) {
    let (mut decoder, mut out, mut time) = (Decoder::default(), Vec::new(), 0.0);
    let results = events.iter().map(|(from, event)| {
        time += 1.0;
        decoder.feed(*from, event, time, |m| {
            assert_eq!(m.timestamp(), time);
            out.push(m.bytes().to_vec());
        })
    });
    let results = results.collect();
    (out, results)
}

fn message() -> impl Strategy<Value = Vec<u8>> {
    let d7 = || 0_u8..128;
    prop_oneof![
        (0x80_u8..0xC0, d7(), d7()).prop_map(|(s, a, b)| vec![s, a, b]),
        (0xC0_u8..0xE0, d7()).prop_map(|(s, a)| vec![s, a]),
        (0xE0_u8..0xF0, d7(), d7()).prop_map(|(s, a, b)| vec![s, a, b]),
        (prop::sample::select(vec![0xF1_u8, 0xF3]), d7()).prop_map(|(s, a)| vec![s, a]),
        (d7(), d7()).prop_map(|(a, b)| vec![0xF2, a, b]),
        prop::sample::select(vec![0xF6_u8, 0xF8, 0xFA, 0xFB, 0xFC, 0xFE, 0xFF])
            .prop_map(|s| vec![s]),
        prop::collection::vec(d7(), 0..700).prop_map(|d| [vec![0xF0], d, vec![0xF7]].concat()),
    ]
}

proptest! {
    #[test]
    fn b1_random_sequences_round_trip(messages in prop::collection::vec(message(), 0..20)) {
        let all = messages.iter().flat_map(|m| events(m).unwrap());
        let (out, results) = decode(&all.map(|e| (KEYS, e)).collect::<Vec<_>>());
        prop_assert_eq!(out, messages);
        prop_assert!(results.iter().all(Result::is_ok));
    }

    #[test]
    fn b1_random_events_never_panic(
        events in prop::collection::vec(
            (any::<u8>(), any::<[u8; 12]>(), prop::collection::vec(any::<u8>(), 0..8)), 0..40),
    ) {
        let events: Vec<_> = events
            .into_iter()
            .map(|(kind, data, ext)| (KEYS, SeqEvent { kind, data, ext }))
            .collect();
        decode(&events);
    }
}

#[test]
fn b1_every_message_kind_round_trips() {
    for status in 0x80..=0xFF_u8 {
        let bytes = match status {
            0xC0..=0xDF | 0xF1 | 0xF3 => vec![status, 127],
            0x80..=0xEF | 0xF2 => vec![status, 5, 127],
            0xF0 => vec![0xF0, 1, 0xF7],
            0xF4 | 0xF5 | 0xF7 | 0xF9 | 0xFD => {
                assert_eq!(events(&[status]), Err(E::NotSendable));
                continue;
            }
            _ => vec![status],
        };
        let sent = events(&bytes).unwrap().remove(0);
        assert_eq!(decode(&[(KEYS, sent)]), (vec![bytes], vec![Ok(())]));
    }
}

#[test]
fn b1_event_fields_follow_the_documented_layout() {
    let first = |bytes: &[u8]| events(bytes).unwrap().remove(0);
    let note = first(&[0x93, 60, 100]);
    assert_eq!((note.kind, &note.data[..4]), (6, &[3, 60, 100, 0][..]));
    // Pitch bend is signed around the centre.
    assert_eq!(first(&[0xE1, 0, 64]), control(13, 1, 0, 0));
    assert_eq!(first(&[0xE1, 0, 0]), control(13, 1, 0, -8192));
    assert_eq!(first(&[0xB0, 7, 9]), control(10, 0, 7, 9));
}

#[test]
fn b1_wide_controllers_become_controller_messages() {
    let value = (3 << 7) | 4;
    let cases = [
        (
            control(14, 1, 7, value),
            vec![vec![0xB1, 7, 3], vec![0xB1, 39, 4]],
        ),
        (control(14, 1, 70, 9), vec![vec![0xB1, 70, 9]]),
        (
            control(15, 0, (1 << 7) | 2, value),
            vec![
                vec![0xB0, 99, 1],
                vec![0xB0, 98, 2],
                vec![0xB0, 6, 3],
                vec![0xB0, 38, 4],
            ],
        ),
        (
            control(16, 0, 2, value),
            vec![
                vec![0xB0, 101, 0],
                vec![0xB0, 100, 2],
                vec![0xB0, 6, 3],
                vec![0xB0, 38, 4],
            ],
        ),
    ];
    for (event, expected) in cases {
        assert_eq!(decode(&[(KEYS, event)]), (expected, vec![Ok(())]));
    }
}

#[test]
fn b1_malformed_events_give_coded_errors() {
    let mut note = control(kind::NOTE_ON, 0, 0, 0);
    note.data[1] = 128;
    for event in [
        note,
        control(kind::CONTROLLER, 16, 7, 0),
        control(kind::CONTROLLER, 0, 128, 0),
        control(kind::CONTROLLER, 0, 7, -1),
        control(kind::CONTROL_14, 0, 70, 128),
        control(kind::PITCH_BEND, 0, 0, 8192),
        control(kind::PITCH_BEND, 0, 0, i32::MIN),
        control(kind::PITCH_BEND, 0, 0, i32::MAX),
        control(kind::SONG_POSITION, 0, 0, 1 << 14),
        control(kind::NRPN, 0, 1 << 14, 0),
        sysex(&[0xF0, 0x90, 0xF7]),
        sysex(&[0xF7, 0xF7]),
    ] {
        let (out, results) = decode(&[(KEYS, event)]);
        assert_eq!((out, results), (vec![], vec![Err(E::MalformedEvent)]));
    }
    // Events with no MIDI message are not errors.
    let other = control(kind::PORT_START, 200, 0, 0);
    assert_eq!(decode(&[(KEYS, other)]), (vec![], vec![Ok(())]));
    let meta = MidiMessage::meta(0x51, &[1, 2, 3]).unwrap();
    assert_eq!(events(meta.bytes()), Err(E::NotSendable));
}

#[test]
fn b1_sysex_reassembles_at_every_split_point() {
    let whole: Vec<u8> = [&[0xF0, 1, 2, 3, 4, 5, 6][..], &[0xF7]].concat();
    for a in 0..=whole.len() {
        for b in a..=whole.len() {
            let parts = [&whole[..a], &whole[a..b], &whole[b..]];
            // Real-time messages and other senders may come in between.
            let (out, results) = decode(&[
                (KEYS, sysex(parts[0])),
                (KEYS, events(&[0xF8]).unwrap().remove(0)),
                (KEYS, sysex(parts[1])),
                (OTHER, sysex(&whole)),
                (KEYS, sysex(parts[2])),
            ]);
            let is = |m: &[u8]| out.iter().filter(|o| *o == m).count();
            assert_eq!((out.len(), is(&whole), is(&[0xF8])), (3, 2, 1));
            assert!(results.iter().all(Result::is_ok), "split at {a} and {b}");
        }
    }
}

#[test]
fn b1_large_sysex_splits_into_small_events() {
    let data: Vec<u8> = (0..1000).map(|i| (i % 128) as u8).collect();
    let message = MidiMessage::sysex(&data).unwrap();
    let sent = events(message.bytes()).unwrap();
    assert_eq!(sent.len(), 1002_usize.div_ceil(SYSEX_CHUNK));
    assert!(
        sent.iter()
            .all(|e| e.kind == 130 && e.ext.len() <= SYSEX_CHUNK)
    );
    let (out, _) = decode(&sent.into_iter().map(|e| (KEYS, e)).collect::<Vec<_>>());
    assert_eq!(out, [message.bytes()]);
}

#[test]
fn b1_broken_sysex_is_dropped_and_reported() {
    let note = events(&[0x90, 1, 2]).unwrap().remove(0);
    let (out, results) = decode(&[
        (KEYS, sysex(&[5, 0xF7])),
        (KEYS, sysex(&[0xF0, 1])),
        (KEYS, sysex(&[0xF0, 2, 0xF7])),
        (KEYS, sysex(&[0xF0, 3])),
        (KEYS, note),
        (KEYS, sysex(&[4, 0xF7])),
    ]);
    assert_eq!(out, [vec![0xF0, 2, 0xF7], vec![0x90, 1, 2]]);
    let bad = Err(E::SysExSequence);
    assert_eq!(results, [bad, Ok(()), bad, Ok(()), bad, bad]);

    let mut decoder = Decoder::default();
    assert_eq!(decoder.feed(KEYS, &sysex(&[0xF0, 1]), 0.0, |_| {}), Ok(()));
    decoder.reset();
    assert_eq!(decoder.feed(KEYS, &sysex(&[0xF7]), 0.0, |_| {}), bad);
    let mut first = vec![0; MAX_SYSEX_BYTES];
    first[0] = 0xF0;
    assert_eq!(decoder.feed(KEYS, &sysex(&first), 0.0, |_| {}), Ok(()));
    let result = decoder.feed(KEYS, &sysex(&[0xF7]), 0.0, |_| panic!("too long"));
    assert_eq!(result, Err(E::SysExTooLong));
}

#[test]
fn b1_errors_are_catalogued_and_map_to_the_contract() {
    let catalogue = include_str!("../../../../../errors/device.toml");
    let errno = -13;
    for (error, nearest) in [
        (E::Open { errno }, DeviceError::NotOpen),
        (E::PortCreate { errno }, DeviceError::NotOpen),
        (E::Connect { errno }, DeviceError::NotOpen),
        (E::Connect { errno: -19 }, DeviceError::Disconnected),
        (E::Send { errno }, DeviceError::NotOpen),
        (E::Send { errno: -2 }, DeviceError::Disconnected),
        (E::MalformedEvent, DeviceError::UnsupportedSetup),
        (E::SysExSequence, DeviceError::UnsupportedSetup),
        (E::SysExTooLong, DeviceError::UnsupportedSetup),
        (E::NotSendable, DeviceError::UnsupportedSetup),
        (E::ThreadStart, DeviceError::NotOpen),
        (E::UmpUnsupported, DeviceError::UnsupportedSetup),
        (E::UmpOpen { errno: -16 }, DeviceError::NotOpen),
        (E::InvalidUmpDetails, DeviceError::UnsupportedSetup),
        (E::MalformedUmp, DeviceError::UnsupportedSetup),
        (E::Device(DeviceError::NotFound), DeviceError::NotFound),
    ] {
        assert!(catalogue.contains(&format!("\"{}\"", error.code().as_str())));
        assert_eq!(DeviceError::from(error), nearest);
        assert_eq!(error.errno().is_some(), error.to_string().contains("errno"));
    }
}
