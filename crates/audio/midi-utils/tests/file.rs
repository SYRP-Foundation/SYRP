// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Tests for work/specs/WP-2.1-08.md, increment 1: B1 (the model) and B3 (writing).

use std::io::{self, Write};

use syrp_error::Diagnostic;
use syrp_midi::MidiMessage;
use syrp_midi_utils::MidiMessageSequence;
use syrp_midi_utils::file::{MidiFile, MidiFileError, SmfType, TimeFormat};

fn sequence(events: &[(f64, &[u8])]) -> MidiMessageSequence {
    let mut seq = MidiMessageSequence::new();
    for (time, bytes) in events {
        let m = MidiMessage::from_bytes(bytes).unwrap();
        seq.add_event(m, *time).unwrap();
    }
    seq
}

fn chunk(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let len = u32::try_from(data.len()).unwrap();
    [&id[..], &len.to_be_bytes(), data].concat()
}

/// The bytes of the one track chunk written for `track`.
fn write_track(track: &MidiMessageSequence) -> Result<Vec<u8>, MidiFileError> {
    let mut file = MidiFile::new();
    file.add_track(track);
    let mut out = Vec::new();
    file.write_to(&mut out, SmfType::Single)?;
    Ok(out[22..].to_vec())
}

const END: [u8; 3] = [0xFF, 0x2F, 0x00];

#[test]
fn b1_tracks_are_copied_in_and_cleared() {
    let mut seq = sequence(&[(5.0, &[0xC0, 1])]);
    let mut file = MidiFile::default();
    assert_eq!((file.num_tracks(), file.last_timestamp()), (0, None));
    file.add_track(&seq);
    seq.clear();
    file.add_track(&sequence(&[(2.0, &[0xC0, 2])]));
    file.add_track(&MidiMessageSequence::new());
    assert_eq!(file.num_tracks(), 3);
    assert_eq!(file.track(0).unwrap().len(), 1);
    assert!(file.track(3).is_none());
    assert_eq!(file.last_timestamp(), Some(5.0));
    file.set_ticks_per_quarter_note(96).unwrap();
    file.clear();
    assert_eq!((file.num_tracks(), file.last_timestamp()), (0, None));
    assert_eq!(file.time_format(), TimeFormat::TicksPerQuarterNote(96));
}

#[test]
fn b1_time_format_accepts_only_what_the_header_allows() {
    let mut file = MidiFile::new();
    assert_eq!(file.time_format().header_code(), 480);
    for ticks in [1, 0x7FFF] {
        file.set_ticks_per_quarter_note(ticks).unwrap();
        assert_eq!(
            i32::from(file.time_format().header_code()),
            i32::from(ticks)
        );
    }
    for (fps, high) in [(24, 0xE8), (25, 0xE7), (29, 0xE3), (30, 0xE2)] {
        file.set_smpte_time_format(fps, 80).unwrap();
        assert_eq!(file.time_format().header_code().to_be_bytes(), [high, 80]);
    }
    let before = file.clone();
    for bad in [
        file.set_ticks_per_quarter_note(0),
        file.set_ticks_per_quarter_note(0x8000),
        file.set_smpte_time_format(30, 0),
        file.set_smpte_time_format(60, 4),
    ] {
        assert_eq!(bad, Err(MidiFileError::InvalidTimeFormat));
    }
    assert_eq!(file, before);
}

#[test]
fn b3_writes_running_status_and_an_end_of_track_event() {
    let seq = sequence(&[
        (0.0, &[0x90, 60, 1]),
        (0.0, &[0x90, 64, 1]),
        (200.0, &[0x90, 60, 0]),
        (200.0, &[0xFF, 0x06, 1, b'm']),
        (200.0, &[0x90, 64, 0]),
        (201.0, &[0xF0, 1, 2, 0xF7]),
        (201.0, &[0xC0, 1]),
        (201.0, &[0xC0, 2]),
        (201.0, &[0xF8]),
        (201.0, &[0xC0, 3]),
        (201.0, &[0xFF]),
    ]);
    let expected = [
        &[0, 0x90, 60, 1, 0, 64, 1][..],
        &[0x81, 0x48, 60, 0],
        &[0, 0xFF, 0x06, 1, b'm'],
        &[0, 0x90, 64, 0],
        &[1, 0xF0, 3, 1, 2, 0xF7],
        &[0, 0xC0, 1, 0, 2],
        &[0, 0xF7, 1, 0xF8],
        &[0, 0xC0, 3],
        &[0, 0xF7, 1, 0xFF],
        &[0],
        &END,
    ]
    .concat();
    assert_eq!(write_track(&seq).unwrap(), expected);
}

#[test]
fn b3_writes_the_header_and_chunk_lengths() {
    let mut file = MidiFile::new();
    file.set_smpte_time_format(25, 40).unwrap();
    file.add_track(&MidiMessageSequence::new());
    file.add_track(&sequence(&[(0.0, &[0xC0, 1])]));
    let mut out = Vec::new();
    file.write_to(&mut out, SmfType::Pattern).unwrap();
    let expected = [
        chunk(b"MThd", &[0, 2, 0, 2, 0xE7, 40]),
        chunk(b"MTrk", &[0, 0xFF, 0x2F, 0]),
        chunk(b"MTrk", &[0, 0xC0, 1, 0, 0xFF, 0x2F, 0]),
    ];
    assert_eq!(out, expected.concat());
    // An empty file is a valid file of every type.
    let mut empty = Vec::new();
    MidiFile::new()
        .write_to(&mut empty, SmfType::Single)
        .unwrap();
    assert_eq!(empty, chunk(b"MThd", &[0, 0, 0, 0, 1, 0xE0]));
}

#[test]
fn b3_a_track_ends_once_at_its_latest_time_syrp_choice() {
    let end_late = sequence(&[(0.0, &[0xC0, 1]), (9.0, &END)]);
    assert_eq!(
        write_track(&end_late).unwrap(),
        [0, 0xC0, 1, 9, 0xFF, 0x2F, 0]
    );
    let end_early = sequence(&[(1.0, &END), (2.0, &END), (9.0, &[0xC0, 1])]);
    assert_eq!(
        write_track(&end_early).unwrap(),
        [9, 0xC0, 1, 0, 0xFF, 0x2F, 0]
    );
}

#[test]
fn b3_too_many_tracks_is_an_error_and_writes_nothing() {
    let mut file = MidiFile::new();
    file.add_track(&MidiMessageSequence::new());
    file.add_track(&MidiMessageSequence::new());
    let mut out = Vec::new();
    let result = file.write_to(&mut out, SmfType::Single);
    assert_eq!(result, Err(MidiFileError::TooManyTracks));
    for _ in 2..65_536 {
        file.add_track(&MidiMessageSequence::new());
    }
    let result = file.write_to(&mut out, SmfType::Multi);
    assert_eq!(result, Err(MidiFileError::TooManyTracks));
    assert!(out.is_empty());
}

#[test]
fn b3_timestamps_are_rounded_and_checked_syrp_choice() {
    let seq = sequence(&[(0.4, &[0xC0, 1]), (1.5, &[0xC0, 2])]);
    assert_eq!(write_track(&seq).unwrap()[..5], [0, 0xC0, 1, 2, 2]);
    let longest = f64::from(0x0FFF_FFFF);
    let far = sequence(&[(longest, &[0xC0, 1])]);
    assert_eq!(write_track(&far).unwrap()[..4], [0xFF, 0xFF, 0xFF, 0x7F]);
    for bad in [-1.0, longest + 1.0, 1e300, f64::INFINITY, f64::NAN] {
        let result = write_track(&sequence(&[(bad, &[0xC0, 1])]));
        assert_eq!(result, Err(MidiFileError::TimestampOutOfRange), "{bad}");
    }
}

#[test]
fn b3_events_moved_out_of_order_are_written_in_time_order() {
    let mut seq = sequence(&[(0.0, &[0xC0, 1]), (1.0, &[0xC0, 2])]);
    seq.message_mut(0).unwrap().set_timestamp(3.0);
    assert_eq!(
        write_track(&seq).unwrap(),
        [1, 0xC0, 2, 2, 1, 0, 0xFF, 0x2F, 0]
    );
}

#[test]
fn b3_overlong_meta_lengths_are_written_in_their_shortest_form() {
    let seq = sequence(&[(0.0, &[0xFF, 1, 0x80, 0x01, b'a'])]);
    assert_eq!(write_track(&seq).unwrap()[..5], [0, 0xFF, 1, 1, b'a']);
}

struct Broken;

impl Write for Broken {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::StorageFull.into())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn b3_stream_failures_are_reported() {
    let write = MidiFile::new().write_to(&mut Broken, SmfType::Multi);
    assert_eq!(write, Err(MidiFileError::Io(io::ErrorKind::StorageFull)));
}

#[test]
fn b3_every_error_code_is_catalogued() {
    let catalogue = include_str!("../../../../errors/midifile.toml");
    for (code, error) in [
        ("SYRP-MIDIFILE-0003", MidiFileError::InvalidTimeFormat),
        ("SYRP-MIDIFILE-0007", MidiFileError::TooManyTracks),
        ("SYRP-MIDIFILE-0008", MidiFileError::TimestampOutOfRange),
        ("SYRP-MIDIFILE-0009", MidiFileError::TooLong),
        ("SYRP-MIDIFILE-0010", MidiFileError::OutOfMemory),
        (
            "SYRP-MIDIFILE-0011",
            MidiFileError::Io(io::ErrorKind::Other),
        ),
    ] {
        assert_eq!(error.code().as_str(), code);
        let entry = format!("code = \"{code}\"");
        assert!(catalogue.lines().any(|l| l.trim() == entry), "{entry}");
        assert!(!error.to_string().is_empty());
    }
}

#[test]
fn b1_a_new_file_has_480_ticks_per_quarter_note_syrp_choice() {
    let expected = TimeFormat::TicksPerQuarterNote(480);
    assert_eq!(MidiFile::new().time_format(), expected);
}
