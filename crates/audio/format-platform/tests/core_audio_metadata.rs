// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `CoreAudioFormat` metadata, from files AudioToolbox writes (B3).
#![cfg(target_os = "macos")]

#[path = "common/mod.rs"]
pub mod common;

use std::io::Cursor;

use common::apple::{Kind, add_metadata, encode, encode_with};
use common::{read_at, tone};
use syrp_format_api::{AudioReader, CuePoint, LoopKind, MetadataItem, SampleLoop, Tag};
use syrp_format_platform::CoreAudioFormat;

#[test]
fn b3_caf_info_markers_loops_and_midi_are_reported() {
    let info = [
        ("title", "Tone"),
        ("artist", "Søren"),
        ("album", "Test files"),
        ("genre", "Sine"),
        ("year", "2026"),
        ("comments", "two tones"),
        ("track number", "3/9"),
        ("copyright", "nobody"),
        ("encoding application", "syrp tests"),
        ("tempo", "120"),
        ("time signature", "3/4"),
        ("key signature", "F#m"),
    ];
    let midi = b"MThd\0\0\0\x06\0\0\0\0\0\x60";
    let audio = tone(2, 5000);
    let bytes = encode_with(Kind::CafF32, &audio, |file| add_metadata(file, &info, midi));
    let mut r = CoreAudioFormat::new()
        .open(Box::new(Cursor::new(bytes)))
        .unwrap();
    let m = r.metadata();
    let custom = |k: &str| Tag::Custom(k.to_owned());
    let tags = [
        Tag::Title,
        Tag::Artist,
        Tag::Album,
        Tag::Genre,
        Tag::Date,
        Tag::Comment,
        Tag::TrackNumber,
        Tag::Copyright,
        Tag::Encoder,
        custom("tempo"),
        custom("time signature"),
        custom("key signature"),
    ];
    for (tag, (_, value)) in tags.iter().zip(info) {
        assert_eq!(m.tag(tag), Some(value), "{tag:?} in {m:?}");
    }
    let cues = [
        CuePoint::new(1, 1000).with_label("verse"),
        CuePoint::new(2, 2000).with_label("chorus"),
    ];
    for cue in cues {
        assert!(
            m.items().contains(&MetadataItem::Cue(cue.clone())),
            "{cue:?} in {m:?}"
        );
    }
    let loops: Vec<_> = m
        .items()
        .iter()
        .filter(|i| matches!(i, MetadataItem::Loop(_)))
        .collect();
    let want = SampleLoop::new(LoopKind::Forward, 100, 200).unwrap();
    assert_eq!(loops, [&MetadataItem::Loop(want)], "{m:?}");
    let chunk = MetadataItem::Other("midi".to_owned(), midi.to_vec());
    assert!(m.items().contains(&chunk), "{m:?}");
    assert!(read_at(&mut r, 0, 5000) == audio);
}

#[test]
fn b3_files_without_metadata_have_no_cues_or_loops() {
    for kind in [Kind::CafF32, Kind::AacM4a] {
        let r = CoreAudioFormat::new()
            .open(Box::new(Cursor::new(encode(kind, &tone(1, 5000)))))
            .unwrap();
        let tags_only = |i: &MetadataItem| matches!(i, MetadataItem::Tag(..));
        assert!(
            r.metadata().items().iter().all(tags_only),
            "{:?}",
            r.metadata()
        );
    }
}
