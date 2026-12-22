// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B4: writing Ogg Opus, and B3: tags through the writer.

mod common;

use common::*;
use syrp_audio_api::{AudioBlock, ChannelSet};
use syrp_format_api::{
    AnyBlock, AudioFormat, AudioSpec, Metadata, MetadataItem, SampleKind, Tag, WriterOptions,
};
use syrp_format_opus::OpusAudioFormat;

fn spec(rate: f64, channels: ChannelSet) -> AudioSpec {
    AudioSpec::new(rate, channels, 32, SampleKind::Float).unwrap()
}

/// Writes `pcm` (one `Vec` per channel) and returns the file's bytes.
fn write(options: &WriterOptions, pcm: &[Vec<f32>]) -> Vec<u8> {
    let sink = Sink::default();
    let mut w = OpusAudioFormat::new()
        .create_writer(Box::new(sink.clone()), options)
        .unwrap();
    let n = pcm[0].len();
    // In uneven pieces, so frames straddle writes.
    let mut at = 0;
    for step in [1usize, 777, 4000].into_iter().cycle() {
        if at == n {
            break;
        }
        let k = step.min(n - at);
        let flat: Vec<f32> = pcm.iter().flat_map(|c| c[at..at + k].to_vec()).collect();
        let block = AudioBlock::new(&flat, pcm.len(), k, k).unwrap();
        w.write(AnyBlock::F32(block)).unwrap();
        at += k;
    }
    w.finish().unwrap();
    sink.bytes()
}

fn mono_options(quality: Option<u32>) -> WriterOptions {
    let o = WriterOptions::new(spec(48_000.0, ChannelSet::mono()));
    quality.map_or(o.clone(), |q| o.with_quality(q))
}

#[test]
fn b4_written_streams_decode_with_exactly_the_frames_written() {
    for n in [0usize, 1, 959, 960, 48_000 + 333] {
        let bytes = write(&mono_options(None), &[sine(440.0, 0.5, n)]);
        let mut r = reader(bytes);
        assert_eq!(r.length(), n as u64, "{n} frames");
        let got = read(&mut *r, 0, n.max(1));
        assert_eq!(got[0].len(), n.max(1));
    }
}

#[test]
fn b4_snr_per_bitrate() {
    let n = 48_000;
    let pcm = vec![sine(440.0, 0.5, n)];
    let mut previous = f64::MIN;
    for q in 0..8u32 {
        let mut r = reader(write(&mono_options(Some(q)), &pcm));
        let got = read(&mut *r, 0, n);
        let s = snr(&pcm[0][2000..n - 2000], &got[0][2000..n - 2000]);
        assert!(s > 12.0, "quality {q}: {s} dB");
        assert!(s > previous - 3.0, "more bits must not sound worse: {q}");
        previous = s;
    }
}

#[test]
fn b4_other_rates_are_rejected_syrp_choice() {
    let f = OpusAudioFormat::new();
    for rate in [44_100.0, 22_050.0, 96_000.0] {
        let o = WriterOptions::new(spec(rate, ChannelSet::mono()));
        let err = f
            .create_writer(Box::new(Sink::default()), &o)
            .err()
            .unwrap();
        assert!(err.to_string().contains("sample rate"), "{err}");
    }
    let int = AudioSpec::new(48_000.0, ChannelSet::mono(), 32, SampleKind::Int).unwrap();
    assert!(
        f.create_writer(Box::new(Sink::default()), &WriterOptions::new(int))
            .is_err()
    );
    assert!(
        f.create_writer(Box::new(Sink::default()), &mono_options(Some(8)))
            .is_err()
    );
}

#[test]
fn b4_lower_rates_decode_at_48k_with_the_same_duration() {
    for hz in [8_000u32, 12_000, 16_000, 24_000] {
        let n = hz as usize; // one second
        let o = WriterOptions::new(spec(f64::from(hz), ChannelSet::mono()));
        let mut r = reader(write(&o, &[sine(300.0, 0.5, n)]));
        assert_eq!(r.spec().sample_rate(), 48_000.0);
        assert_eq!(r.length(), 48_000, "{hz} Hz");
        let got = read(&mut *r, 0, 48_000);
        // The input has 300/48000 cycles per sample, which at `hz` is a lower tone.
        let want = sine(300.0 * hz as f32 / 48_000.0, 0.5, 48_000);
        let s = snr(&want[3000..45_000], &got[0][3000..45_000]);
        assert!(s > 10.0, "{hz} Hz");
    }
}

#[test]
fn b4_surround_and_unnamed_layouts_round_trip() {
    let freqs = [300.0f32, 500.0, 700.0, 80.0, 900.0, 1100.0];
    let pcm: Vec<Vec<f32>> = freqs.iter().map(|&f| sine(f, 0.3, 24_000)).collect();
    let o = WriterOptions::new(spec(48_000.0, ChannelSet::surround_5_1())).with_quality(7);
    let mut r = reader(write(&o, &pcm));
    assert_eq!(r.spec().channels(), ChannelSet::surround_5_1());
    let got = read(&mut *r, 0, 24_000);
    for c in 0..6 {
        assert!(
            snr(&pcm[c][3000..20_000], &got[c][3000..20_000]) > 8.0,
            "channel {c}"
        );
    }
    // 7.1.4 has no Opus layout name: it goes out as 12 discrete channels.
    let pcm: Vec<Vec<f32>> = (0..12)
        .map(|c| sine(200.0 + 50.0 * c as f32, 0.2, 9600))
        .collect();
    let o = WriterOptions::new(spec(48_000.0, ChannelSet::surround_7_1_4())).with_quality(7);
    let r = reader(write(&o, &pcm));
    assert_eq!(r.spec().channels(), ChannelSet::discrete(12));
    assert_eq!(r.length(), 9600);
}

#[test]
fn b4_output_is_deterministic_and_paged_as_it_goes() {
    let pcm = vec![sine(440.0, 0.5, 48_000 * 5)];
    let a = write(&mono_options(None), &pcm);
    assert_eq!(a, write(&mono_options(None), &pcm));
    // 250 packets at 50 per page: the audio is spread over several pages, not one.
    let pages = a.windows(5).filter(|w| w == b"OggS\0").count();
    assert!(pages >= 7, "{pages} pages");
}

#[test]
fn b4_unfinished_writers_still_end_the_stream_on_drop() {
    let sink = Sink::default();
    let mut w = OpusAudioFormat::new()
        .create_writer(Box::new(sink.clone()), &mono_options(None))
        .unwrap();
    let data = sine(440.0, 0.5, 5000);
    let block = AudioBlock::new(&data, 1, 5000, 5000).unwrap();
    w.write(AnyBlock::F32(block)).unwrap();
    w.flush().unwrap();
    drop(w);
    assert_eq!(reader(sink.bytes()).length(), 5000);
}

#[test]
fn b3_tags_round_trip_through_writer_and_reader() {
    let mut m = Metadata::new();
    m.set_tag(Tag::Title, "Song");
    m.set_tag(Tag::Artist, "Someone");
    m.set_tag(Tag::Album, "Album");
    m.set_tag(Tag::Genre, "Ambient");
    m.set_tag(Tag::Date, "2026");
    m.set_tag(Tag::Comment, "Hello");
    m.set_tag(Tag::TrackNumber, "7");
    m.set_tag(Tag::Copyright, "(c) Me");
    m.set_tag(Tag::Encoder, "Test");
    m.set_tag(Tag::Custom("MOOD".into()), "calm");
    m.set_tag(Tag::Custom("R128_TRACK_GAIN".into()), "-256");
    m.push(MetadataItem::Other(
        "METADATA_BLOCK_PICTURE".into(),
        (0..=255).collect(),
    ));
    let o = mono_options(None).with_metadata(m.clone());
    let r = reader(write(&o, &[sine(440.0, 0.5, 4800)]));
    let got = r.metadata();
    let MetadataItem::Other(key, vendor) = &got.items()[0] else {
        panic!("the vendor comes first");
    };
    assert_eq!(key, "vendor");
    assert!(vendor.starts_with(b"Syrp syrp-format-opus"));
    assert_eq!(&got.items()[1..], m.items());
}

#[test]
fn b4_a_block_with_too_few_channels_is_an_error_not_a_panic() {
    let options = WriterOptions::new(spec(48_000.0, ChannelSet::canonical(2)));
    let sink = Sink::default();
    let mut w = OpusAudioFormat::new()
        .create_writer(Box::new(sink.clone()), &options)
        .unwrap();
    let data = [0.1f32; 100];
    let block = AudioBlock::new(&data, 1, 100, 100).unwrap();
    assert!(w.write(AnyBlock::F32(block)).is_err());
    // Nothing was pushed: a good block of 100 frames still gives exactly 100 frames.
    let data = [0.1f32; 200];
    let block = AudioBlock::new(&data, 2, 100, 100).unwrap();
    w.write(AnyBlock::F32(block)).unwrap();
    w.finish().unwrap();
    assert_eq!(reader(sink.bytes()).length(), 100);
}
