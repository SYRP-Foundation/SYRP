// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Tests for work/specs/WP-2.1-08.md, B1 to B6.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::io::{self, Read, Write};

use proptest::prelude::*;
use syrp_error::Diagnostic;
use syrp_midi::{MidiData, MidiMessage};
use syrp_midi_utils::file::{MidiFile, MidiFileError, ReadLimits, SmfType, TimeFormat};
use syrp_midi_utils::{MidiMessageSequence, message};

/// The events of `track` as `(tick, bytes)`.
fn events(track: &MidiMessageSequence) -> Vec<(f64, Vec<u8>)> {
    track
        .iter()
        .map(|e| (e.time(), e.message().bytes().to_vec()))
        .collect()
}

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

/// A file with 96 ticks per quarter note whose tracks hold `tracks`.
fn smf(kind: u8, tracks: &[&[u8]]) -> Vec<u8> {
    let count = u8::try_from(tracks.len()).unwrap();
    let mut out = chunk(b"MThd", &[0, kind, 0, count, 0, 96]);
    for t in tracks {
        out.extend(chunk(b"MTrk", t));
    }
    out
}

fn read(bytes: &[u8]) -> Result<(MidiFile, SmfType), MidiFileError> {
    MidiFile::read_from(&mut &bytes[..], false, ReadLimits::default())
}

/// The events of a type 0 file whose one track holds `data`.
fn read_track(data: &[u8]) -> Result<Vec<(f64, Vec<u8>)>, MidiFileError> {
    read(&smf(0, &[data])).map(|(file, _)| events(file.track(0).unwrap()))
}

/// The bytes of the one track chunk written for `track`.
fn write_track(track: &MidiMessageSequence) -> Result<Vec<u8>, MidiFileError> {
    let mut file = MidiFile::new();
    file.add_track(track);
    let mut out = Vec::new();
    file.write_to(&mut out, SmfType::Single)?;
    Ok(out[22..].to_vec())
}

fn is_malformed_at(result: Result<Vec<(f64, Vec<u8>)>, MidiFileError>, at: usize) -> bool {
    matches!(result, Err(MidiFileError::MalformedTrack { track: 0, offset, .. }) if offset == at)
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
fn b2_reads_types_0_1_and_2_and_both_time_formats() {
    let end = [&[0][..], &END].concat();
    for (n, kind) in [
        (0, SmfType::Single),
        (1, SmfType::Multi),
        (2, SmfType::Pattern),
    ] {
        let (file, read_kind) = read(&smf(n, &[&end])).unwrap();
        assert_eq!((file.num_tracks(), read_kind), (1, kind));
        assert_eq!(file.time_format(), TimeFormat::TicksPerQuarterNote(96));
    }
    assert_eq!(
        read(&smf(1, &[&end, &end, &end])).unwrap().0.num_tracks(),
        3
    );
    let smpte = chunk(b"MThd", &[0, 1, 0, 0, 0xE2, 0x50]);
    let expected = TimeFormat::Smpte {
        frames_per_second: 30,
        ticks_per_frame: 80,
    };
    assert_eq!(read(&smpte).unwrap().0.time_format(), expected);
}

#[test]
fn b2_expands_running_status_and_accumulates_ticks() {
    // Delta times 0, 0, 200 (two bytes) and 1; a program change takes one data byte.
    let track = [
        0, 0x92, 48, 96, 0, 60, 96, 0x81, 0x48, 48, 0, 1, 0xC3, 5, 0, 6, 0, 0xFF, 0x2F, 0,
    ];
    let expected: Vec<(f64, Vec<u8>)> = vec![
        (0.0, vec![0x92, 48, 96]),
        (0.0, vec![0x92, 60, 96]),
        (200.0, vec![0x92, 48, 0]),
        (201.0, vec![0xC3, 5]),
        (201.0, vec![0xC3, 6]),
        (201.0, END.to_vec()),
    ];
    assert_eq!(read_track(&track).unwrap(), expected);
}

#[test]
fn b2_reads_meta_and_sysex_events() {
    let track = [
        &[0, 0xFF, 0x03, 0x84, 0x00][..],
        &[b'x'; 512],
        &[3, 0xF0, 3, 0x7E, 1, 0xF7],
        &[0],
        &END,
    ]
    .concat();
    let got = read_track(&track).unwrap();
    let name = "x".repeat(512);
    let expected = message::text_meta_event(3, &name).unwrap();
    assert_eq!(got[0], (0.0, expected.bytes().to_vec()));
    assert_eq!(got[1], (3.0, vec![0xF0, 0x7E, 1, 0xF7]));
}

#[test]
fn b2_joins_sysex_packets_at_the_first_packets_time() {
    // The specification's three-packet example, with a marker between two packets.
    let track = [
        &[10, 0xF0, 3, 0x43, 0x12, 0][..],
        &[1, 0xFF, 0x06, 1, b'm'],
        &[0x81, 0x47, 0xF7, 6, 0x43, 0x12, 0, 0x43, 0x12, 0],
        &[0x64, 0xF7, 4, 0x43, 0x12, 0, 0xF7],
        &[0],
        &END,
    ]
    .concat();
    let sysex = [
        0xF0, 0x43, 0x12, 0, 0x43, 0x12, 0, 0x43, 0x12, 0, 0x43, 0x12, 0, 0xF7,
    ];
    let got = read_track(&track).unwrap();
    assert_eq!(got[0], (10.0, sysex.to_vec()));
    assert_eq!(got[1], (11.0, vec![0xFF, 0x06, 1, b'm']));
    assert_eq!(got[2], (310.0, END.to_vec()));
}

#[test]
fn b2_escapes_carry_whole_messages() {
    let track = [
        &[0, 0xF7, 2, 0xF3, 1][..],
        &[1, 0xF7, 8, 0xF8, 0xFF, 0x90, 60, 1, 0xF0, 5, 0xF7],
        &[0, 0xF7, 0],
        &[0],
        &END,
    ]
    .concat();
    let got: Vec<Vec<u8>> = read_track(&track)
        .unwrap()
        .into_iter()
        .map(|e| e.1)
        .collect();
    let expected: [&[u8]; 6] = [
        &[0xF3, 1],
        &[0xF8],
        &[0xFF],
        &[0x90, 60, 1],
        &[0xF0, 5, 0xF7],
        &END,
    ];
    assert_eq!(got, expected);
}

#[test]
fn b2_skips_unknown_chunks_and_longer_headers() {
    let mut bytes = chunk(b"MThd", &[0, 1, 0, 2, 0, 96, 1, 2, 3]);
    for note in [60, 61] {
        bytes.extend(chunk(b"XFIH", b"anything"));
        bytes.extend(chunk(b"MTrk", &[0, 0x90, note, 1]));
    }
    let (file, _) = read(&bytes).unwrap();
    assert_eq!(events(file.track(1).unwrap()), [(0.0, vec![0x90, 61, 1])]);
}

#[test]
fn b2_note_offs_are_created_for_notes_left_on_syrp_choice() {
    let track = [
        &[0, 0x91, 64, 1, 0, 60, 1, 0, 60, 2, 0, 62, 3, 5, 62, 0][..],
        &[4],
        &END,
    ]
    .concat();
    let bytes = smf(1, &[&track, &[0, 0x90, 1, 1]]);
    let limits = ReadLimits::default();
    let (file, _) = MidiFile::read_from(&mut &bytes[..], true, limits).unwrap();
    let seq = file.track(0).unwrap();
    let expected: [(f64, Vec<u8>); 4] = [
        (9.0, vec![0x81, 60, 0]),
        (9.0, vec![0x81, 60, 0]),
        (9.0, vec![0x81, 64, 0]),
        (9.0, END.to_vec()),
    ];
    assert_eq!(events(seq)[5..], expected);
    let pairs: Vec<_> = (0..4).map(|i| seq.index_of_matching_key_up(i)).collect();
    assert_eq!(pairs, [Some(7), Some(5), Some(6), Some(4)]);
    // A track without an end-of-track event gets no such event.
    assert_eq!(events(file.track(1).unwrap())[1], (0.0, vec![0x80, 1, 0]));

    let (plain, _) = MidiFile::read_from(&mut &bytes[..], false, limits).unwrap();
    let seq = plain.track(0).unwrap();
    assert_eq!(seq.len(), 6);
    assert!(seq.iter().all(|e| e.matching_note_off().is_none()));
}

#[test]
fn b2_large_tracks_keep_every_event_in_order() {
    let mut track = Vec::new();
    for i in 0..100_000_u32 {
        let [_, _, hi, lo] = i.to_be_bytes();
        // Pairs of events share a tick.
        track.extend([u8::from(i % 2 == 0), 0xE0, lo & 0x7F, hi & 0x7F]);
    }
    let got = read_track(&track).unwrap();
    assert_eq!(got.len(), 100_000);
    for (i, (time, bytes)) in (0..100_000_u32).zip(&got) {
        assert_eq!(*time, f64::from(i / 2 + 1));
        assert_eq!(bytes[1], i.to_be_bytes()[3] & 0x7F);
    }
}

#[test]
fn b2_bad_headers_are_errors() {
    let header = |data: &[u8]| read(&chunk(b"MThd", data)).unwrap_err();
    for bad in [&b""[..], b"MTh", b"RIFF\0\0\0\x06\0\0\0\0\0\x60"] {
        assert_eq!(read(bad), Err(MidiFileError::NotAMidiFile));
    }
    assert_eq!(header(&[0, 0, 0, 1]), MidiFileError::NotAMidiFile);
    assert_eq!(header(&[0, 3, 0, 1, 0, 96]), MidiFileError::UnsupportedType);
    assert_eq!(header(&[0, 0, 0, 2, 0, 96]), MidiFileError::UnsupportedType);
    for format in [[0, 0], [0xE2, 0], [0x80, 4], [0xFF, 4]] {
        let [a, b] = format;
        assert_eq!(
            header(&[0, 1, 0, 0, a, b]),
            MidiFileError::InvalidTimeFormat
        );
    }
}

#[test]
fn b2_malformed_events_are_errors_with_their_position() {
    let cases: [&[u8]; 14] = [
        // Delta time and length longer than four bytes.
        &[0x80, 0x80, 0x80, 0x80, 0, 0xC0, 1],
        &[0, 0xFF, 1, 0x80, 0x80, 0x80, 0x80, 0],
        // A delta time with no event, and an unfinished one.
        &[0],
        &[0x81],
        // Running status with nothing to repeat; a data byte above 0x7F.
        &[0, 60, 1],
        &[0, 0x90, 60, 0x80],
        // Bare system messages and a meta type above 0x7F.
        &[0, 0xF1, 0],
        &[0, 0xF8],
        &[0, 0xFF, 0x80, 0],
        // SysEx with a status byte inside, and one interrupted by another SysEx.
        &[0, 0xF0, 3, 0x90, 1, 0xF7],
        &[0, 0xF0, 1, 1],
        // Events running past the chunk.
        &[0, 0x90, 60],
        &[0, 0xF0, 5, 1, 0xF7],
        &[0, 0xFF, 0x2F, 1],
    ];
    for case in cases {
        assert!(is_malformed_at(read_track(case), 0), "{case:x?}");
    }
    let second = [0, 0xC0, 1, 0, 0xF4];
    assert!(is_malformed_at(read_track(&second), 3));
    let interrupted = [0, 0xF0, 1, 1, 0, 0x90, 60, 1];
    assert!(is_malformed_at(read_track(&interrupted), 4));
    let twice = [0, 0xF0, 1, 1, 0, 0xF0, 1, 0xF7];
    assert!(is_malformed_at(read_track(&twice), 4));
}

#[test]
fn b2_truncated_files_are_errors_syrp_choice() {
    let track = [&[0, 0x90, 60, 1, 0][..], &END].concat();
    let bytes = smf(1, &[&track, &track]);
    for len in 8..bytes.len() {
        assert_eq!(read(&bytes[..len]), Err(MidiFileError::Truncated), "{len}");
    }
    // A skipped chunk that is cut short.
    let mut skipped = chunk(b"MThd", &[0, 1, 0, 1, 0, 96]);
    skipped.extend(b"XFIH\0\0\0\x09abc");
    assert_eq!(read(&skipped), Err(MidiFileError::Truncated));
}

#[test]
fn b2_track_length_decides_where_a_track_ends_syrp_choice() {
    // One byte too short: the last event runs past the chunk.
    let mut short = smf(0, &[&[0, 0x90, 60, 1]]);
    short[21] = 3;
    let result = read(&short).map(|_| Vec::new());
    assert!(is_malformed_at(result, 0));
    // No end-of-track event: none is invented.
    assert_eq!(read_track(&[0, 0xC0, 1]).unwrap().len(), 1);
    assert_eq!(read_track(&[]).unwrap().len(), 0);
    // Anything after the end-of-track event is skipped.
    let tail = [&[0][..], &END, &[0xF4, 0xF4]].concat();
    assert_eq!(read_track(&tail).unwrap().len(), 1);
}

#[test]
fn b2_reading_stops_after_the_declared_tracks_syrp_choice() {
    let mut bytes = smf(0, &[&[0, 0xC0, 1]]);
    bytes.extend(b"rest");
    let mut input = &bytes[..];
    MidiFile::read_from(&mut input, true, ReadLimits::default()).unwrap();
    assert_eq!(input, b"rest");
}

#[test]
fn b2_running_status_ends_at_meta_and_sysex_events_syrp_choice() {
    for between in [
        &[0, 0xFF, 1, 0][..],
        &[0, 0xF0, 1, 0xF7],
        &[0, 0xF7, 1, 0xF8],
    ] {
        let track = [&[0, 0x90, 60, 1][..], between, &[0, 60, 0]].concat();
        assert!(is_malformed_at(read_track(&track), 4 + between.len()));
    }
}

#[test]
fn b2_unclosed_sysex_and_partial_escapes_are_errors_syrp_choice() {
    let unclosed = [&[0, 0xF0, 1, 1, 0][..], &END].concat();
    assert!(is_malformed_at(read_track(&unclosed), 4));
    for escape in [&[1, 2][..], &[0x90, 60], &[0xF0, 1], &[0xF2, 1, 0x80]] {
        let len = u8::try_from(escape.len()).unwrap();
        let track = [&[0, 0xF7, len][..], escape].concat();
        assert!(is_malformed_at(read_track(&track), 0), "{escape:x?}");
    }
}

#[test]
fn b2_limits_are_enforced() {
    let track = [&[0, 0x90, 60, 1, 0][..], &END].concat();
    let bytes = smf(1, &[&track, &track]);
    let read = |limits, offs| MidiFile::read_from(&mut &bytes[..], offs, limits).map(|_| ());
    let limits = ReadLimits::default();
    let exceeded = Err(MidiFileError::LimitExceeded);
    let len = bytes.len() as u64;

    assert_eq!(read(limits.with_max_tracks(2), true), Ok(()));
    assert_eq!(read(limits.with_max_tracks(1), true), exceeded);
    assert_eq!(read(limits.with_max_events(4), false), Ok(()));
    assert_eq!(read(limits.with_max_events(3), false), exceeded);
    // Created note offs count.
    assert_eq!(read(limits.with_max_events(6), true), Ok(()));
    assert_eq!(read(limits.with_max_events(5), true), exceeded);
    assert_eq!(read(limits.with_max_bytes(len), true), Ok(()));
    assert_eq!(read(limits.with_max_bytes(len - 1), true), exceeded);

    // A 4 GiB claim is refused before anything is read for it.
    let mut huge = chunk(b"MThd", &[0, 0, 0, 1, 0, 96]);
    huge.extend(b"MTrk\xFF\xFF\xFF\xFF");
    let result = MidiFile::read_from(&mut &huge[..], true, limits);
    assert_eq!(result, Err(MidiFileError::LimitExceeded));
    // Escapes can hold many messages in few bytes; the limit applies inside one too.
    let escape = [&[0, 0xF7, 100][..], &[0xF8; 100]].concat();
    let few = limits.with_max_events(99);
    let result = MidiFile::read_from(&mut &smf(0, &[&escape])[..], true, few);
    assert_eq!(result, Err(MidiFileError::LimitExceeded));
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
    assert_eq!(read(&empty).unwrap(), (MidiFile::new(), SmfType::Single));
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

impl Read for Broken {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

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
    let read = MidiFile::read_from(&mut Broken, true, ReadLimits::default());
    let denied = MidiFileError::Io(io::ErrorKind::PermissionDenied);
    assert_eq!(read, Err(denied));
    let write = MidiFile::new().write_to(&mut Broken, SmfType::Multi);
    assert_eq!(write, Err(MidiFileError::Io(io::ErrorKind::StorageFull)));
}

#[test]
fn b2_every_error_code_is_catalogued() {
    let catalogue = include_str!("../../../../errors/midifile.toml");
    let errors = [
        MidiFileError::NotAMidiFile,
        MidiFileError::UnsupportedType,
        MidiFileError::InvalidTimeFormat,
        MidiFileError::Truncated,
        read_track(&[0]).unwrap_err(),
        MidiFileError::LimitExceeded,
        MidiFileError::TooManyTracks,
        MidiFileError::TimestampOutOfRange,
        MidiFileError::TooLong,
        MidiFileError::OutOfMemory,
        MidiFileError::Io(io::ErrorKind::Other),
    ];
    for (n, error) in (1..).zip(errors) {
        let code = format!("SYRP-MIDIFILE-{n:04}");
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

fn file_of(tracks: &[MidiMessageSequence]) -> MidiFile {
    let mut file = MidiFile::new();
    file.set_ticks_per_quarter_note(100).unwrap();
    for t in tracks {
        file.add_track(t);
    }
    file
}

/// A tempo event setting a quarter note to `us` microseconds.
fn tempo(us: u32) -> Vec<u8> {
    message::tempo_meta_event(us).unwrap().bytes().to_vec()
}

fn assert_times(file: &MidiFile, track: usize, expected: &[f64]) {
    let got: Vec<f64> = file
        .track(track)
        .unwrap()
        .iter()
        .map(|e| e.time())
        .collect();
    assert_eq!(got.len(), expected.len());
    for (a, b) in got.iter().zip(expected) {
        assert!((a - b).abs() < 1e-9, "{got:?} is not {expected:?}");
    }
}

#[test]
fn b4_tempo_changes_in_any_track_apply_to_every_track() {
    let notes: Vec<(f64, &[u8])> = [0.0, 50.0, 100.0, 200.0, 300.0, 400.0]
        .iter()
        .map(|t| (*t, &[0xC0, 1][..]))
        .collect();
    let mut file = file_of(&[
        sequence(&notes),
        sequence(&[(100.0, &tempo(1_000_000))]),
        sequence(&[(300.0, &tempo(250_000))]),
    ]);
    file.convert_timestamp_ticks_to_seconds();
    // 0.5 s per quarter to tick 100, then 1 s to tick 300, then 0.25 s.
    assert_times(&file, 0, &[0.0, 0.25, 0.5, 1.5, 2.5, 2.75]);
    assert_times(&file, 1, &[0.5]);
    assert_times(&file, 2, &[2.5]);
    assert!((file.last_timestamp().unwrap() - 2.75).abs() < 1e-9);
}

#[test]
fn b4_a_file_without_tempo_events_plays_at_120_bpm_syrp_choice() {
    let mut on = sequence(&[(100.0, &[0x90, 1, 1]), (200.0, &[0x80, 1, 0])]);
    on.update_matched_pairs();
    let mut file = file_of(&[on]);
    file.convert_timestamp_ticks_to_seconds();
    assert_times(&file, 0, &[0.5, 1.0]);
    assert_eq!(file.track(0).unwrap().index_of_matching_key_up(0), Some(1));
}

#[test]
fn b4_smpte_files_use_absolute_time_and_ignore_tempo() {
    let track = sequence(&[(0.0, &tempo(1_000_000)), (1000.0, &[0xC0, 1])]);
    for (fps, ticks, seconds) in [
        (25, 40, 1.0),
        (24, 100, 1000.0 / 2400.0),
        (30, 80, 1000.0 / 2400.0),
        (29, 100, 10.0 * 1001.0 / 30_000.0),
    ] {
        let mut file = file_of(std::slice::from_ref(&track));
        file.set_smpte_time_format(fps, ticks).unwrap();
        file.convert_timestamp_ticks_to_seconds();
        assert_times(&file, 0, &[0.0, seconds]);
    }
}

#[test]
fn b4_odd_tempo_events_syrp_choice() {
    // At one tick the last tempo wins; a zero tempo and one of the wrong size are ignored.
    let mut file = file_of(&[
        sequence(&[(0.0, &tempo(250_000)), (100.0, &[0xC0, 1])]),
        sequence(&[
            (0.0, &tempo(1_000_000)),
            (0.0, &tempo(0)),
            (0.0, &[0xFF, 0x51, 2, 1, 1]),
        ]),
    ]);
    file.convert_timestamp_ticks_to_seconds();
    assert_times(&file, 0, &[0.0, 1.0]);
}

#[test]
fn b4_finds_tempo_time_and_key_signature_events_in_every_track() {
    let time_sig = message::time_signature_meta_event(3, 4).unwrap();
    let key_sig = message::key_signature_meta_event(-2, true).unwrap();
    let file = file_of(&[
        sequence(&[(5.0, &tempo(2)), (6.0, time_sig.bytes()), (7.0, &END)]),
        sequence(&[(1.0, &tempo(1)), (2.0, key_sig.bytes()), (5.0, &tempo(3))]),
    ]);
    // Found events join what the destination already holds.
    let mut tempos = sequence(&[(3.0, &[0xC0, 1])]);
    file.find_all_tempo_events(&mut tempos).unwrap();
    let expected = [
        (1.0, tempo(1)),
        (3.0, vec![0xC0, 1]),
        (5.0, tempo(2)),
        (5.0, tempo(3)),
    ];
    assert_eq!(events(&tempos), expected);
    let mut found = MidiMessageSequence::new();
    file.find_all_time_sig_events(&mut found).unwrap();
    assert_eq!(events(&found), [(6.0, time_sig.bytes().to_vec())]);
    found.clear();
    file.find_all_key_sig_events(&mut found).unwrap();
    assert_eq!(events(&found), [(2.0, key_sig.bytes().to_vec())]);
}

/// The type 0 example of the Standard MIDI Files 1.0 specification.
const SPEC_TYPE_0: &[u8] = b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk\0\0\0\x3B\
    \0\xFF\x58\x04\x04\x02\x18\x08\0\xFF\x51\x03\x07\xA1\x20\
    \0\xC0\x05\0\xC1\x2E\0\xC2\x46\0\x92\x30\x60\0\x3C\x60\
    \x60\x91\x43\x40\x60\x90\x4C\x20\x81\x40\x82\x30\x40\0\x3C\x40\
    \0\x81\x43\x40\0\x80\x4C\x40\0\xFF\x2F\0";

/// The specification's type 1 example: the same music in four tracks.
const SPEC_TYPE_1: &[u8] = b"MThd\0\0\0\x06\0\x01\0\x04\0\x60\
    MTrk\0\0\0\x14\0\xFF\x58\x04\x04\x02\x18\x08\0\xFF\x51\x03\x07\xA1\x20\x83\0\xFF\x2F\0\
    MTrk\0\0\0\x10\0\xC0\x05\x81\x40\x90\x4C\x20\x81\x40\x4C\0\0\xFF\x2F\0\
    MTrk\0\0\0\x0F\0\xC1\x2E\x60\x91\x43\x40\x82\x20\x43\0\0\xFF\x2F\0\
    MTrk\0\0\0\x15\0\xC2\x46\0\x92\x30\x60\0\x3C\x60\x83\0\x30\0\0\x3C\0\0\xFF\x2F\0";

#[test]
fn b5_the_specifications_examples_read_and_write_byte_for_byte() {
    for (bytes, kind, tracks) in [
        (SPEC_TYPE_0, SmfType::Single, 1),
        (SPEC_TYPE_1, SmfType::Multi, 4),
    ] {
        let (mut file, read_kind) = read(bytes).unwrap();
        assert_eq!((file.num_tracks(), read_kind), (tracks, kind));
        assert_eq!(file.last_timestamp(), Some(384.0));
        let mut out = Vec::new();
        file.write_to(&mut out, kind).unwrap();
        assert_eq!(out, bytes);
        // 384 ticks are four quarter notes of half a second.
        file.convert_timestamp_ticks_to_seconds();
        assert_eq!(file.last_timestamp(), Some(2.0));
    }
}

#[test]
fn b5_the_specifications_variable_length_quantities_are_written_exactly() {
    let table: [(u32, &[u8]); 12] = [
        (0, &[0]),
        (0x40, &[0x40]),
        (0x7F, &[0x7F]),
        (0x80, &[0x81, 0]),
        (0x2000, &[0xC0, 0]),
        (0x3FFF, &[0xFF, 0x7F]),
        (0x4000, &[0x81, 0x80, 0]),
        (0x10_0000, &[0xC0, 0x80, 0]),
        (0x1F_FFFF, &[0xFF, 0xFF, 0x7F]),
        (0x20_0000, &[0x81, 0x80, 0x80, 0]),
        (0x800_0000, &[0xC0, 0x80, 0x80, 0]),
        (0xFFF_FFFF, &[0xFF, 0xFF, 0xFF, 0x7F]),
    ];
    for (value, bytes) in table {
        let track = write_track(&sequence(&[(f64::from(value), &END)])).unwrap();
        assert_eq!(track, [bytes, &END].concat());
        assert_eq!(read_track(&track).unwrap()[0].0, f64::from(value));
    }
}

/// Any message a track can hold, except the end-of-track event.
fn any_message() -> impl Strategy<Value = Vec<u8>> {
    let data = || prop::collection::vec(0_u8..0x80, 0..200);
    let meta = (0_u8..0x80, prop::collection::vec(any::<u8>(), 0..200))
        .prop_filter("end of track", |(kind, _)| *kind != 0x2F)
        .prop_map(|(kind, d)| MidiMessage::meta(kind, &d).unwrap().bytes().to_vec());
    prop_oneof![
        // Few statuses, so that running status is common.
        6 => (0x8E_u8..0x92, 0_u8..0x80, 0_u8..0x80).prop_map(|(s, a, b)| vec![s, a, b]),
        3 => (0xBF_u8..0xC2, 0_u8..0x80, 0_u8..0x80)
            .prop_map(|(s, a, b)| if s < 0xC0 { vec![s, a, b] } else { vec![s, a] }),
        2 => meta,
        1 => data().prop_map(|d| MidiMessage::sysex(&d).unwrap().bytes().to_vec()),
        1 => prop::sample::select(vec![vec![0xF1, 5], vec![0xF2, 1, 2], vec![0xF8], vec![0xFF]]),
    ]
}

fn any_track() -> impl Strategy<Value = MidiMessageSequence> {
    let event = (0_u32..100_000, any_message());
    (prop::collection::vec(event, 0..40), 100_000_u32..200_000).prop_map(|(events, end)| {
        let mut seq = MidiMessageSequence::new();
        for (time, bytes) in events {
            let m = MidiMessage::from_bytes(&bytes).unwrap();
            seq.add_event(m, f64::from(time)).unwrap();
        }
        seq.add_event(message::end_of_track(), f64::from(end))
            .unwrap();
        seq
    })
}

fn any_file() -> impl Strategy<Value = MidiFile> {
    prop::collection::vec(any_track(), 0..4).prop_map(|tracks| file_of(&tracks))
}

fn to_bytes(file: &MidiFile) -> Vec<u8> {
    let mut out = Vec::new();
    file.write_to(&mut out, SmfType::Multi).unwrap();
    out
}

thread_local! {
    /// Bytes allocated on this thread and their peak, while `peak_of` runs. Const-initialised
    /// with no destructor, so the allocator can use it without allocating.
    static HEAP: Cell<Option<(isize, isize)>> = const { Cell::new(None) };
}

/// Forwards to `System` and tracks this thread's live bytes.
struct Counting;

fn note(change: isize) {
    let _ = HEAP.try_with(|heap| {
        if let Some((live, peak)) = heap.get() {
            heap.set(Some((live + change, peak.max(live + change))));
        }
    });
}

// SAFETY: every method forwards to `System` with its arguments unchanged (`realloc` uses the
// default, which calls these two); `note` only uses a thread-local `Cell` and never allocates.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note(layout.size().cast_signed());
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract, passed on unchanged.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        note(-layout.size().cast_signed());
        // SAFETY: `ptr` came from `System` through this allocator with `layout`.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// The most heap `f` had in use at once on this thread, in bytes.
fn peak_of(f: impl FnOnce()) -> usize {
    HEAP.with(|heap| heap.set(Some((0, 0))));
    f();
    let (_, peak) = HEAP.with(|heap| heap.replace(None)).unwrap();
    peak.unsigned_abs()
}

/// Reads damaged input under small limits: any result is fine, a panic or a large
/// allocation is not.
fn read_within_limits(bytes: &[u8]) {
    let (max_bytes, max_events) = (4096_u16, 100_u16);
    let limits = ReadLimits::default()
        .with_max_bytes(max_bytes.into())
        .with_max_events(max_events.into());
    let peak = peak_of(|| {
        let _ = MidiFile::read_from(&mut &bytes[..], true, limits);
    });
    // The chunk, its messages and one merge copy, plus the bookkeeping of each event.
    let allowed = 4 * usize::from(max_bytes) + 400 * usize::from(max_events) + 4096;
    assert!(peak <= allowed, "{peak} bytes in use, {allowed} allowed");
}

proptest! {
    #[test]
    fn b5_written_files_read_back_the_same(file in any_file()) {
        let bytes = to_bytes(&file);
        let (back, kind) = read(&bytes).unwrap();
        prop_assert_eq!(kind, SmfType::Multi);
        prop_assert_eq!(&back, &file);
        prop_assert_eq!(to_bytes(&back), bytes);
    }

    #[test]
    fn b5_damaged_files_never_panic_or_allocate_past_the_limits(
        file in any_file(),
        flips in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..6),
        cut in any::<prop::sample::Index>(),
    ) {
        let mut bytes = to_bytes(&file);
        for (at, value) in flips {
            let at = at.index(bytes.len());
            bytes[at] = value;
        }
        read_within_limits(&bytes);
        read_within_limits(&bytes[..cut.index(bytes.len())]);
    }

    #[test]
    fn b5_random_track_data_never_panics(data in prop::collection::vec(any::<u8>(), 0..300)) {
        read_within_limits(&smf(0, &[&data]));
    }
}

#[test]
fn b5_declared_lengths_are_not_trusted_for_allocation() {
    let mut bytes = chunk(b"MThd", &[0, 1, 0xFF, 0xFF, 0, 96]);
    bytes.extend(b"MTrk\x7F\xFF\xFF\xFF\0\xC0\x01");
    let limits = ReadLimits::default()
        .with_max_bytes(u64::MAX)
        .with_max_tracks(usize::MAX);
    let peak = peak_of(|| {
        let result = MidiFile::read_from(&mut &bytes[..], true, limits);
        assert_eq!(result, Err(MidiFileError::Truncated));
    });
    assert!(
        peak <= 1 << 17,
        "{peak} bytes in use for a {} byte file",
        bytes.len()
    );
}

/// The value of the string field `name` on a line of a scenario file.
fn field<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let (_, rest) = line.split_once(&format!("\"{name}\": \""))?;
    rest.split('"').next()
}

/// The names of the scenario's inputs that Syrp accepts, and how many it rejects.
fn accepted(scenario: &str) -> (Vec<&str>, usize) {
    let mut names = Vec::new();
    let mut rejected = 0;
    for line in scenario.lines() {
        let (Some(name), Some(hex)) = (field(line, "name"), field(line, "hex")) else {
            continue;
        };
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        match read(&bytes) {
            Ok(_) => names.push(name),
            Err(_) => rejected += 1,
        }
    }
    (names, rejected)
}

#[test]
fn b6_scenario_inputs_are_accepted_and_rejected_as_their_notes_say() {
    let valid = include_str!("../../../../parity/scenarios/midi/midi_file/read_valid.json");
    let (names, rejected) = accepted(valid);
    assert_eq!((names.len(), rejected), (16, 0));
    let malformed = include_str!("../../../../parity/scenarios/midi/midi_file/read_malformed.json");
    let expected = [
        "no_end_of_track",
        "events_after_end_of_track",
        "extra_track",
    ];
    assert_eq!(accepted(malformed), (expected.to_vec(), 19));
}
