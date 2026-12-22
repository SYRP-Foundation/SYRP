// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `WindowsMediaAudioFormat` against files Media Foundation and `syrp-format-wav` write
//! (B4, B5). Every test that decodes skips when Media Foundation is not installed.
#![cfg(windows)]

mod common;

use std::io::{self, Cursor, Read, Seek, SeekFrom};

use common::windows::{add_tags, available, encode_aac};
use common::{RATE, read_at, snr, survives_damage, tone16, wav16};
use proptest::prelude::*;
use syrp_audio_api::{AudioBlockMut, ChannelSet};
use syrp_error::Diagnostic;
use syrp_format_api::{AudioFormat, AudioReader, AudioSpec, SampleKind, Tag, WriterOptions};
use syrp_format_platform::{PlatformError, WindowsMediaAudioFormat, WindowsMediaReader};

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
fn b4_mpeg4_tags_are_reported() {
    if !available() {
        return;
    }
    let texts: [(&[u8; 4], &str, Tag); 6] = [
        (b"\xA9nam", "Tone", Tag::Title),
        (b"\xA9ART", "Søren", Tag::Artist),
        (b"\xA9alb", "Test files", Tag::Album),
        (b"\xA9gen", "Sine", Tag::Genre),
        (b"\xA9day", "2026", Tag::Date),
        (b"\xA9cmt", "two tones", Tag::Comment),
    ];
    let raw = texts.clone().map(|(name, text, _)| (name, text));
    let r = open(add_tags(encode_aac(&tone16(2, 5000)), &raw, 3));
    let m = r.metadata();
    let missing: Vec<_> = texts
        .iter()
        .filter(|(_, text, tag)| m.tag(tag) != Some(*text))
        .collect();
    assert!(missing.is_empty(), "missing {missing:?} in {m:?}");
    assert_eq!(m.tag(&Tag::TrackNumber), Some("3"), "{m:?}");
}

#[test]
fn b4_wav_and_mp3_tags_are_reported() {
    if !available() {
        return;
    }
    let expect = |r: &WindowsMediaReader, tags: &[(Tag, &str)]| {
        let m = r.metadata();
        let missing: Vec<_> = tags.iter().filter(|(t, v)| m.tag(t) != Some(*v)).collect();
        assert!(missing.is_empty(), "missing {missing:?} in {m:?}");
    };
    let mut wav = wav16(&tone16(1, 5000));
    wav.extend(b"LIST\x20\0\0\0INFOINAM\x06\0\0\0Tones\0ICOP\x06\0\0\0No one");
    let riff = (wav.len() - 8) as u32;
    wav[4..8].copy_from_slice(&riff.to_le_bytes());
    let tags = [(Tag::Title, "Tones"), (Tag::Copyright, "No one")];
    expect(&open(wav), &tags);

    let tags = [
        (b"TIT2", Tag::Title, "Tones"),
        (b"TPE1", Tag::Artist, "Joe"),
        (b"TCOP", Tag::Copyright, "2026 Joe"),
        (b"TENC", Tag::Encoder, "syrp tests"),
    ];
    let frames: Vec<u8> = tags
        .iter()
        .flat_map(|(id, _, text)| {
            let head = [0, 0, 0, text.len() as u8 + 1, 0, 0, 0];
            [&id[..], &head, text.as_bytes()].concat()
        })
        .collect();
    assert!(frames.len() < 128, "the size takes one byte");
    let mut mp3 = [&b"ID3\x03\0\0\0\0\0"[..], &[frames.len() as u8], &frames].concat();
    // Silent MPEG-1 layer 3 frames: 128 kbit/s at 44.1 kHz.
    let mut frame = [0u8; 417];
    frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
    mp3.extend(frame.repeat(100));
    let mut r = open(mp3);
    expect(&r, &tags.map(|(_, tag, text)| (tag, text)));
    assert_eq!(r.spec().sample_rate(), 44_100.0);
    assert!(read_at(&mut r, 0, 1000).iter().flatten().all(|&v| v == 0.0));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(12))]
    #[test]
    fn b5_reads_after_a_seek_equal_one_long_read(
        reads in proptest::collection::vec((0..FRAMES as u64, 1usize..9000), 1..8)
    ) {
        if !available() {
            return Ok(());
        }
        let audio = tone16(2, FRAMES);
        for bytes in [wav16(&audio), encode_aac(&audio)] {
            let mut r = open(bytes);
            let whole = read_at(&mut r, 0, FRAMES);
            for &(start, n) in &reads {
                let n = n.min(FRAMES - start as usize);
                let part = read_at(&mut r, start, n);
                for (p, w) in part.iter().zip(&whole) {
                    let w = &w[start as usize..start as usize + n];
                    let bad = p.iter().zip(w).position(|(a, b)| a != b);
                    prop_assert!(bad.is_none(), "at {start}+{bad:?} of {n}");
                }
            }
        }
    }
}

#[test]
fn b4_can_read_knows_the_signatures_syrp_choice() {
    let format = WindowsMediaAudioFormat::new();
    let asf = [
        0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0, 0xAA, 0, 0x62, 0xCE, 0x6C,
    ];
    for good in [
        &asf[..],
        b"RIFF\0\0\0\0WAVE",
        b"\0\0\0\x18ftypmp42",
        b"ID3\x04",
        &[0xFF, 0xFB],
        &[0xFF, 0xF1],
        &[0xFF, 0xF9],
    ] {
        assert!(format.can_read(good), "{good:?}");
    }
    for bad in [
        &b""[..],
        b"RIFF\0\0\0\0AVI ",
        b"fLaC",
        &[0xFF; 64],
        &[0; 64],
        &asf[..15],
    ] {
        assert!(!format.can_read(bad), "{bad:?}");
    }
}

/// Fails every read once `after` bytes were read.
struct Failing(Cursor<Vec<u8>>, usize);

impl Read for Failing {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min(self.1);
        if n == 0 {
            return Err(io::Error::other("unplugged"));
        }
        let n = self.0.read(&mut buf[..n])?;
        self.1 -= n;
        Ok(n)
    }
}

impl Seek for Failing {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.0.seek(pos)
    }
}

#[test]
fn b4_a_failing_stream_is_an_io_error_not_an_os_status() {
    if !available() {
        return;
    }
    let bytes = wav16(&tone16(2, 10 * FRAMES));
    let format = WindowsMediaAudioFormat::new();
    let at_open = Failing(Cursor::new(bytes.clone()), 0);
    let err = format.open(Box::new(at_open)).unwrap_err();
    assert!(
        matches!(&err, PlatformError::Io(e) if e.to_string() == "unplugged"),
        "{err}"
    );

    let mut r = format
        .create_reader(Box::new(Failing(Cursor::new(bytes), 1_000_000)))
        .unwrap();
    let mut out = vec![0.0f32; 20 * FRAMES];
    let block = AudioBlockMut::new(&mut out, 2, 10 * FRAMES, 10 * FRAMES).unwrap();
    let err = r.read_samples(block.into(), 0).unwrap_err();
    assert_eq!(err.code().as_str(), "SYRP-FORMAT-0001", "{err}");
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

#[test]
fn b5_damaged_files_never_crash() {
    if !available() {
        return;
    }
    let format = WindowsMediaAudioFormat::new();
    let audio = tone16(2, 20_000);
    survives_damage(&format, &wav16(&audio));
    survives_damage(&format, &encode_aac(&audio));
}
