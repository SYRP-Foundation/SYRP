// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `WindowsMediaAudioFormat` against files Media Foundation and `syrp-format-wav` write
//! (B4, B5). Every test that decodes skips when Media Foundation is not installed.
#![cfg(windows)]

mod common;

use std::io::Cursor;

use common::windows::{available, encode_aac};
use common::{RATE, read_at, snr, tone16, wav16};
use syrp_audio_api::ChannelSet;
use syrp_error::Diagnostic;
use syrp_format_api::{AudioFormat, AudioReader, AudioSpec, SampleKind, WriterOptions};
use syrp_format_platform::{WindowsMediaAudioFormat, WindowsMediaReader};

const FRAMES: usize = 50_001;

fn open(bytes: Vec<u8>) -> WindowsMediaReader {
    WindowsMediaAudioFormat::new()
        .open(Box::new(Cursor::new(bytes)))
        .unwrap()
}

#[test]
fn b4_wav_pcm_decodes_bit_exactly() {
    if !available() {
        return;
    }
    for channels in [1, 2, 6] {
        let audio = tone16(channels, FRAMES);
        let mut r = open(wav16(&audio));
        let spec = *r.spec();
        assert_eq!(spec.channels(), ChannelSet::canonical(channels as u32));
        assert_eq!((spec.sample_rate(), spec.bits_per_sample()), (RATE, 16));
        assert_eq!(spec.sample_kind(), SampleKind::Int);
        assert_eq!(r.length(), FRAMES as u64);
        assert!(
            read_at(&mut r, 0, FRAMES) == audio,
            "{channels} channels differ"
        );
    }
}

#[test]
fn b4_aac_decodes_in_time_with_the_container_length() {
    if !available() {
        return;
    }
    let audio = tone16(2, FRAMES);
    let mut r = open(encode_aac(&audio));
    assert_eq!(r.spec().sample_rate(), RATE);
    assert_eq!(r.spec().channels(), ChannelSet::stereo());
    assert_eq!(
        (r.spec().bits_per_sample(), r.spec().is_float()),
        (32, true)
    );
    // Media Foundation's MPEG-4 files count whole 1,024-frame packets.
    let extra = r.length() - FRAMES as u64;
    assert!(extra < 1024, "{extra} frames too long");
    // A shift by a packet would make this negative.
    let ratio = snr(&audio, &read_at(&mut r, 0, FRAMES));
    assert!(ratio > 15.0, "{ratio:.1} dB");
}

#[test]
fn b4_junk_is_not_recognised_and_writing_is_refused() {
    let format = WindowsMediaAudioFormat::new();
    if available() {
        let err = format
            .open(Box::new(Cursor::new(vec![0x55; 4096])))
            .unwrap_err();
        assert_eq!(err.code().as_str(), "SYRP-FORMAT-0400", "{err}");
    }
    let spec = AudioSpec::new(RATE, ChannelSet::stereo(), 16, SampleKind::Int).unwrap();
    let out = Box::new(Cursor::new(Vec::new()));
    let err = format
        .create_writer(out, &WriterOptions::new(spec))
        .err()
        .unwrap();
    assert!(err.to_string().contains("SYRP-FORMAT-0404"), "{err}");
}
