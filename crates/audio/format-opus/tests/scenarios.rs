// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B6: the parity scenario inputs under `parity/scenarios/formats/opus/` are exactly what the
//! writer produces. Run with `SYRP_BLESS=1` to regenerate them after a writer change.

mod common;

use std::path::PathBuf;

use common::*;
use syrp_audio_api::{AudioBlock, ChannelSet};
use syrp_format_api::{AnyBlock, AudioFormat, AudioSpec, Metadata, SampleKind, Tag, WriterOptions};
use syrp_format_opus::OpusAudioFormat;

/// The scenario signal (see `scenario.schema.json`): channel `c`, frame `i`.
fn tone(frames: usize, channels: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(frames * channels);
    for c in 0..channels {
        let hz = 300.0 + 100.0 * c as f32;
        for i in 0..frames {
            out.push(0.5 * (std::f32::consts::TAU * hz * i as f32 / 48_000.0).sin());
        }
    }
    out
}

/// (file name, channels, frames, quality, tags)
type Input = (
    &'static str,
    usize,
    usize,
    u32,
    &'static [(Tag, &'static str)],
);

const INPUTS: [Input; 3] = [
    ("mono_q4.opus", 1, 9_600, 4, &[]),
    (
        "stereo_q2_tags.opus",
        2,
        7_200,
        2,
        &[(Tag::Title, "Ramp"), (Tag::Artist, "Syrp")],
    ),
    ("six_q7.opus", 6, 4_800, 7, &[]),
];

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../parity/scenarios/formats/opus")
}

fn produce(input: &Input) -> Vec<u8> {
    let (_, channels, frames, quality, tags) = input;
    let spec = AudioSpec::new(
        48_000.0,
        ChannelSet::canonical(*channels as u32),
        32,
        SampleKind::Float,
    )
    .unwrap();
    let mut meta = Metadata::new();
    for (tag, value) in tags.iter() {
        meta.set_tag(tag.clone(), *value);
    }
    let options = WriterOptions::new(spec)
        .with_quality(*quality)
        .with_metadata(meta);
    let sink = Sink::default();
    let mut w = OpusAudioFormat::new()
        .create_writer(Box::new(sink.clone()), &options)
        .unwrap();
    let data = tone(*frames, *channels);
    let block = AudioBlock::new(&data, *channels, *frames, *frames).unwrap();
    w.write(AnyBlock::F32(block)).unwrap();
    w.finish().unwrap();
    sink.bytes()
}

#[test]
fn b6_scenario_inputs_are_what_the_writer_produces() {
    let bless = std::env::var_os("SYRP_BLESS").is_some();
    let read_json = std::fs::read_to_string(dir().join("read.json")).unwrap();
    for input in &INPUTS {
        let path = dir().join("inputs").join(input.0);
        let bytes = produce(input);
        if bless {
            std::fs::write(&path, &bytes).unwrap();
        }
        assert_eq!(
            std::fs::read(&path).unwrap(),
            bytes,
            "{} is stale: rerun with SYRP_BLESS=1",
            input.0
        );
        assert!(
            read_json.contains(&format!("\"inputs/{}\"", input.0)),
            "read.json names {}",
            input.0
        );
        let r = reader(bytes);
        assert_eq!(
            (r.length(), r.spec().channel_count()),
            (input.2 as u64, input.1)
        );
    }
}

#[test]
fn b6_scenario_signal_matches_the_schema_formula() {
    let t = tone(2, 2);
    assert_eq!(t[0], 0.0);
    let want = 0.5 * (std::f32::consts::TAU * 300.0 / 48_000.0).sin();
    assert_eq!(t[1], want);
    assert_eq!(t[2], 0.0);
}
