// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Tests for work/specs/WP-2.1-08.md: B1 (the model), B2 (reading) and B3 (writing).

use std::io::{self, Read, Write};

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
