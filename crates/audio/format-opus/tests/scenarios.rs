// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B6: the parity scenario inputs under `parity/scenarios/formats/opus/` decode to the scenario
//! signal. Run with `SYRP_BLESS=1` to regenerate them after a writer change.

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

/// The committed inputs are what the scenarios say they are. Bytes are not compared: libopus
/// float encoding is not bit-exact across architectures. `SYRP_BLESS=1` rewrites the files.
#[test]
fn b6_scenario_inputs_decode_to_the_scenario_signal() {
    let bless = std::env::var_os("SYRP_BLESS").is_some();
    let read_json = std::fs::read_to_string(dir().join("read.json")).unwrap();
    for input in &INPUTS {
        let path = dir().join("inputs").join(input.0);
        if bless {
            std::fs::write(&path, produce(input)).unwrap();
        }
        assert!(
            read_json.contains(&format!("\"inputs/{}\"", input.0)),
            "read.json names {}",
            input.0
        );
        let bytes = std::fs::read(&path)
            .unwrap_or_else(|e| panic!("{}: {e}; rerun with SYRP_BLESS=1", input.0));
        let (channels, frames) = (input.1, input.2);
        let mut r = reader(bytes);
        assert_eq!(
            (r.length(), r.spec().channel_count()),
            (frames as u64, channels)
        );
        let items = r.metadata().items();
        let tags: Vec<_> = items.iter().skip(1).collect();
        assert_eq!(tags.len(), input.4.len(), "{}", input.0);
        for (item, (tag, value)) in tags.iter().zip(input.4) {
            let mut m = Metadata::new();
            m.set_tag(tag.clone(), *value);
            assert_eq!(**item, m.items()[0], "{}", input.0);
        }
        let want = tone(frames, channels);
        let got = read(&mut *r, 0, frames);
        for (c, channel) in got.iter().enumerate() {
            // The 5.1 LFE channel (index 3) is low-passed by the encoder; its 600 Hz tone is lost.
            if channels == 6 && c == 3 {
                continue;
            }
            let db = snr(&want[c * frames..(c + 1) * frames], channel);
            assert!(db > 15.0, "{} channel {c}: {db} dB", input.0);
        }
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
