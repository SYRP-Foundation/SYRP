// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B6: the parity scenario inputs under `parity/scenarios/formats/ogg/` are what the B4 writer
//! produces. Run with `SYRP_BLESS=1` to regenerate them after a writer change. Encoder output
//! is not compared byte for byte (libvorbis rounding may differ between platforms); each input
//! must decode to the signal in the schema, with its length and tags.

mod common;

use std::path::PathBuf;

use common::*;
use syrp_format_api::{Metadata, MetadataItem, Tag};

/// (file name, rate, channels, frames, quality, title and artist)
type Input = (
    &'static str,
    f64,
    usize,
    usize,
    u32,
    Option<(&'static str, &'static str)>,
);

const INPUTS: [Input; 3] = [
    ("mono_44100.ogg", 44_100.0, 1, 3000, 5, None),
    (
        "stereo_tags.ogg",
        48_000.0,
        2,
        2000,
        8,
        Some(("Sine", "Syrp")),
    ),
    ("six_48000.ogg", 48_000.0, 6, 1200, 5, None),
];

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../parity/scenarios/formats/ogg")
}

/// The schema's signal: channel `c` is a sine of 1000 * (c + 1) Hz at amplitude 0.5.
fn signal(rate: f64, channels: usize, frames: usize) -> Vec<Vec<f32>> {
    (0..channels)
        .map(|c| {
            (0..frames)
                .map(|i| {
                    let phase = std::f64::consts::TAU * 1000.0 * (c + 1) as f64 * i as f64 / rate;
                    (0.5 * phase.sin()) as f32
                })
                .collect()
        })
        .collect()
}

fn produce(input: &Input) -> Vec<u8> {
    let (_, rate, channels, frames, quality, tags) = *input;
    let mut meta = Metadata::new();
    if let Some((title, artist)) = tags {
        meta.set_tag(Tag::Title, title);
        meta.set_tag(Tag::Artist, artist);
    }
    write_ogg(rate, &signal(rate, channels, frames), Some(quality), meta).unwrap()
}

#[test]
fn b6_scenario_inputs_decode_to_the_schema_signal() {
    let bless = std::env::var_os("SYRP_BLESS").is_some();
    let scenario = std::fs::read_to_string(dir().join("read.json")).unwrap();
    for input in &INPUTS {
        let path = dir().join("inputs").join(input.0);
        if bless {
            std::fs::write(&path, produce(input)).unwrap();
        }
        let bytes = std::fs::read(&path).unwrap();
        assert!(
            scenario.contains(&format!("\"inputs/{}\"", input.0)),
            "read.json names {}",
            input.0
        );
        let (_, rate, channels, frames, _, tags) = *input;
        let mut r = open(bytes).unwrap();
        assert_eq!(
            (r.length(), r.spec().channel_count()),
            (frames as u64, channels),
            "{}",
            input.0
        );
        assert_eq!(r.spec().sample_rate(), rate);
        let title = r.metadata().tag(&Tag::Title).map(str::to_owned);
        assert_eq!(title.as_deref(), tags.map(|t| t.0), "{}", input.0);
        let artist = r.metadata().tag(&Tag::Artist);
        assert_eq!(artist, tags.map(|t| t.1));
        let vendor = r
            .metadata()
            .items()
            .iter()
            .any(|i| matches!(i, MetadataItem::Other(n, _) if n == "vendor"));
        assert!(vendor);
        // Channel 0 (the first tone) is the same in canonical and Vorbis order; it must match.
        let got = read(&mut *r, 0, frames).unwrap();
        let want = signal(rate, channels, frames);
        assert!(snr_db(&want[0], &got[..frames]) > 15.0, "{}", input.0);
    }
}

#[test]
fn b6_scenario_signal_matches_the_schema_formula() {
    let s = signal(48_000.0, 2, 3);
    assert_eq!(s[0][0], 0.0);
    let want = (0.5 * (std::f64::consts::TAU * 1000.0 * 2.0 / 48_000.0).sin()) as f32;
    assert_eq!(
        s[1][1],
        (0.5 * (std::f64::consts::TAU * 2000.0 / 48_000.0).sin()) as f32
    );
    assert_eq!(s[0][2].to_bits(), want.to_bits());
}
