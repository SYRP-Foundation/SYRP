//! B6: the input files of the parity scenarios are what the writers produce, and Syrp opens each
//! as the scenario expects. Run with `SYRP_BLESS=1` to write them again after a writer change.
#![cfg(all(feature = "wav", feature = "aiff", feature = "flac"))]

mod common;

use std::path::PathBuf;

use common::encode_with;
use syrp_format_aiff::AiffAudioFormat;
use syrp_format_api::AudioFormat;
use syrp_format_flac::FlacAudioFormat;
use syrp_format_wav::WavAudioFormat;
use syrp_formats::{AudioFormatManager, FormatsError, SubsectionReader};

/// The scenario signal (see each `scenario.schema.json`).
fn ramp(ch: usize, frame: u64) -> f32 {
    let (c, i) = (ch as u64, frame);
    let v = (i * (37 + 6 * c) + 1000 * c) % 65_536;
    (v as f32 - 32_768.0) / 32_768.0
}

fn dir(name: &str) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../parity/scenarios/formats");
    root.join(name)
}

/// Checks `inputs/<file>` against `bytes`, and that some scenario next to it uses the file.
fn check(scenarios: &str, file: &str, bytes: &[u8]) {
    let path = dir(scenarios).join("inputs").join(file);
    if std::env::var_os("SYRP_BLESS").is_some() {
        std::fs::write(&path, bytes).unwrap();
    }
    let found = std::fs::read(&path).unwrap();
    assert!(found == bytes, "{file} is stale: rerun with SYRP_BLESS=1");
    let used = std::fs::read_dir(dir(scenarios))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .any(|path| {
            let text = std::fs::read_to_string(path).unwrap();
            text.contains(&format!("\"inputs/{file}\""))
        });
    assert!(used, "no scenario uses {file}");
}

#[test]
fn b6_manager_scenario_inputs_open_with_the_format_of_their_content() {
    let make = |format: &dyn AudioFormat| encode_with(format, 48_000.0, 2, 300, ramp);
    let (wav, aiff, flac) = (
        make(&WavAudioFormat::new()),
        make(&AiffAudioFormat::new()),
        make(&FlacAudioFormat::new()),
    );
    let mut formats = AudioFormatManager::new();
    formats.register_basic_formats();
    for (file, bytes) in [
        ("right.wav", &wav),
        ("right.aiff", &aiff),
        ("right.flac", &flac),
        ("flac_inside.wav", &flac),
        ("wav_inside.aiff", &wav),
        ("aiff_inside.flac", &aiff),
        ("wav_inside", &wav),
    ] {
        check("manager", file, bytes);
        let path = dir("manager").join("inputs").join(file);
        let r = formats.create_reader_for_path(&path).unwrap().unwrap();
        assert_eq!((r.length(), r.spec().channel_count()), (300, 2), "{file}");
    }
    let open = |file| formats.create_reader_for_path(&dir("manager").join("inputs").join(file));
    check("manager", "text_inside.wav", b"This is not an audio file.");
    assert!(open("text_inside.wav").unwrap().is_none());
    check("manager", "cut_short.wav", &wav[..20]);
    assert!(matches!(
        open("cut_short.wav"),
        Err(FormatsError::Unreadable { .. })
    ));
    // The windows of `subsection.json`.
    for (start, length, want) in [(250, 200, 50), (300, 10, 0), (50, 0, 0)] {
        let r = SubsectionReader::new(open("right.wav").unwrap().unwrap(), start, length);
        assert_eq!(syrp_format_api::AudioReader::length(&r), want);
    }
}

#[test]
fn b6_sampler_scenario_inputs_are_what_the_writer_produces() {
    let wav = WavAudioFormat::new();
    let mono = encode_with(&wav, 48_000.0, 1, 500, ramp);
    check("sampler", "mono_48k.wav", &mono);
    let stereo = encode_with(&wav, 24_000.0, 2, 200, ramp);
    check("sampler", "stereo_24k.wav", &stereo);
}

#[test]
fn b6_scenario_signal_matches_the_schema_formula() {
    let want = [-32_768.0, -32_731.0, -32_694.0].map(|v: f32| v / 32_768.0);
    assert_eq!([0, 1, 2].map(|i| ramp(0, i)), want);
    assert_eq!(ramp(1, 2), (1000.0 + 86.0 - 32_768.0) / 32_768.0);
}
