// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `CoreAudioFormat` against files AudioToolbox and `syrp-format-wav` write (B2, B3, B5).
#![cfg(target_os = "macos")]

mod common;

use std::io::{self, Cursor, Read, Seek, SeekFrom};

use common::apple::{Kind, encode};
use common::{RATE, read_at, snr, survives_damage, tone, tone16, wav16};
use proptest::prelude::*;
use syrp_audio_api::{AudioBlockMut, ChannelSet};
use syrp_error::Diagnostic;
use syrp_format_api::{
    AudioFormat, AudioReader, AudioSpec, FormatError, SampleKind, WriterOptions,
};
use syrp_format_platform::{CoreAudioFormat, CoreAudioReader, PlatformError};

/// Not a multiple of any packet length.
const FRAMES: usize = 50_001;

fn open(bytes: Vec<u8>) -> CoreAudioReader {
    CoreAudioFormat::new()
        .open(Box::new(Cursor::new(bytes)))
        .unwrap()
}

#[test]
fn b2_wav_pcm_decodes_bit_exactly() {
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
        let part: Vec<_> = audio.iter().map(|c| c[20_000..23_000].to_vec()).collect();
        assert!(read_at(&mut r, 20_000, 3000) == part, "after a seek");
    }
}

#[test]
fn b2_caf_float_and_apple_lossless_decode_exactly() {
    for (kind, bits, sample) in [
        (Kind::CafF32, 32, SampleKind::Float),
        (Kind::Alac16M4a, 16, SampleKind::Int),
    ] {
        let audio = match kind {
            Kind::CafF32 => tone(2, FRAMES),
            _ => tone16(2, FRAMES),
        };
        let mut r = open(encode(kind, &audio));
        assert_eq!(r.spec().channels(), ChannelSet::stereo());
        assert_eq!(
            (r.spec().bits_per_sample(), r.spec().sample_kind()),
            (bits, sample)
        );
        assert_eq!(r.length(), FRAMES as u64, "{kind:?}");
        assert!(read_at(&mut r, 0, FRAMES) == audio, "{kind:?} differs");
    }
}

#[test]
fn b2_aac_has_the_encoded_length_and_no_priming() {
    let audio = tone(2, FRAMES);
    let mut r = open(encode(Kind::AacM4a, &audio));
    assert_eq!(r.spec().sample_rate(), RATE);
    assert_eq!(
        (r.spec().bits_per_sample(), r.spec().is_float()),
        (32, true)
    );
    assert_eq!(r.length(), FRAMES as u64);
    // Any leftover priming would shift the tones and drop the ratio below 10 dB.
    let ratio = snr(&audio, &read_at(&mut r, 0, FRAMES));
    println!("AAC SNR: {ratio:.1} dB");
    assert!(ratio > 30.0, "{ratio:.1} dB");
}

#[test]
fn b2_f64_blocks_and_fewer_channels_read_the_same_samples() {
    let audio = tone16(2, 1000);
    let mut r = open(wav16(&audio));
    let mut out = vec![0.0f64; 1000];
    r.read_samples(
        AudioBlockMut::new(&mut out, 1, 1000, 1000).unwrap().into(),
        0,
    )
    .unwrap();
    assert!(out.iter().zip(&audio[0]).all(|(a, b)| *a == f64::from(*b)));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(12))]
    #[test]
    fn b5_reads_after_a_seek_equal_one_long_read(
        reads in proptest::collection::vec((0..FRAMES as u64, 1usize..9000), 1..8)
    ) {
        for kind in [Kind::AacM4a, Kind::Alac16M4a, Kind::CafF32] {
            let mut r = open(encode(kind, &tone16(2, FRAMES)));
            let whole = read_at(&mut r, 0, FRAMES);
            for &(start, n) in &reads {
                let n = n.min(FRAMES - start as usize);
                let part = read_at(&mut r, start, n);
                for (p, w) in part.iter().zip(&whole) {
                    let w = &w[start as usize..start as usize + n];
                    let bad = p.iter().zip(w).position(|(a, b)| a != b);
                    prop_assert!(bad.is_none(), "{kind:?} at {start}+{bad:?} of {n}");
                }
            }
        }
    }
}

#[test]
fn b2_can_read_asks_audiotoolbox_about_the_header() {
    let format = CoreAudioFormat::new();
    let audio = tone16(2, FRAMES);
    for (name, bytes) in [
        ("wav", wav16(&audio)),
        ("aac", encode(Kind::AacM4a, &audio)),
        ("alac", encode(Kind::Alac16M4a, &audio)),
        ("caf", encode(Kind::CafF32, &audio)),
    ] {
        assert!(format.can_read(&bytes), "{name}: whole file");
        for n in [64, 512, 4096] {
            let e = format
                .open(Box::new(Cursor::new(bytes[..n].to_vec())))
                .err();
            println!("{name}, first {n} bytes: {e:?}");
            assert!(
                format.can_read(&bytes[..n]),
                "{name}: first {n} bytes: {e:?}"
            );
        }
    }
    for junk in [
        &b""[..],
        b"x",
        &[0; 64],
        &[0xFF; 64],
        b"plain text, long enough to look at",
    ] {
        let e = format.open(Box::new(Cursor::new(junk.to_vec()))).err();
        println!("junk {junk:?}: {e:?}");
        assert!(!format.can_read(junk), "{junk:?}: {e:?}");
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
fn b2_a_failing_stream_is_an_io_error_not_an_os_status() {
    let bytes = wav16(&tone16(2, FRAMES));
    let at_open = Failing(Cursor::new(bytes.clone()), 0);
    let err = CoreAudioFormat::new().open(Box::new(at_open)).unwrap_err();
    assert!(matches!(&err, PlatformError::Io(e) if e.to_string() == "unplugged"));

    let later = Failing(Cursor::new(bytes), 60_000);
    let mut r = CoreAudioFormat::new()
        .create_reader(Box::new(later))
        .unwrap();
    let mut out = vec![0.0f32; 2 * FRAMES];
    let block = AudioBlockMut::new(&mut out, 2, FRAMES, FRAMES).unwrap();
    let err = r.read_samples(block.into(), 0).unwrap_err();
    assert_eq!(err.code().as_str(), "SYRP-FORMAT-0001");
    assert!(err.to_string().contains("unplugged"), "{err}");
}

#[test]
fn b2_junk_is_not_recognised() {
    let err = CoreAudioFormat::new()
        .create_reader(Box::new(Cursor::new(vec![0x55; 4096])))
        .err()
        .unwrap();
    assert!(matches!(err, FormatError::InvalidData { .. }), "{err}");
    assert!(err.to_string().contains("SYRP-FORMAT-0400"), "{err}");
}

#[test]
fn b3_format_is_read_only_syrp_choice() {
    let format = CoreAudioFormat::new();
    assert!(format.sample_rates().is_empty() && format.bit_depths().is_empty());
    let spec = AudioSpec::new(RATE, ChannelSet::stereo(), 16, SampleKind::Int).unwrap();
    let out = Box::new(Cursor::new(Vec::new()));
    let err = format
        .create_writer(out, &WriterOptions::new(spec))
        .err()
        .unwrap();
    assert_eq!(err.code().as_str(), "SYRP-FORMAT-0003");
    assert!(err.to_string().contains("SYRP-FORMAT-0404"), "{err}");
}

#[test]
fn b5_damaged_files_never_crash() {
    let format = CoreAudioFormat::new();
    let audio = tone16(2, 20_000);
    survives_damage(&format, &wav16(&audio));
    for kind in [Kind::AacM4a, Kind::Alac16M4a, Kind::CafF32] {
        survives_damage(&format, &encode(kind, &audio));
    }
}
