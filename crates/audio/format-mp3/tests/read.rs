// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1 and B2: format description, probing, decoding, length, junk, and unsupported streams.

mod common;

use std::io::Cursor;

use common::*;
use syrp_error::Diagnostic;
use syrp_format_api::{AudioFormat, FormatError};
use syrp_format_mp3::Mp3AudioFormat;

fn message(r: Result<Box<dyn syrp_format_api::AudioReader>, FormatError>) -> String {
    r.err().expect("expected an error").to_string()
}

#[test]
fn b1_describes_itself_as_read_only() {
    let f = Mp3AudioFormat::new();
    assert_eq!(f.name(), "MP3 file");
    assert_eq!(f.file_extensions(), &["mp3"]);
    assert!(f.sample_rates().is_empty() && f.bit_depths().is_empty());
    assert!(f.matches_extension("song.MP3"));
    let err = f
        .create_writer(
            Box::new(Cursor::new(Vec::new())),
            &syrp_format_api::WriterOptions::new(
                syrp_format_api::AudioSpec::new(
                    44_100.0,
                    syrp_audio_api::ChannelSet::stereo(),
                    32,
                    syrp_format_api::SampleKind::Float,
                )
                .unwrap(),
            ),
        )
        .err()
        .unwrap();
    assert!(err.to_string().contains("SYRP-FORMAT-0206"), "{err}");
}

#[test]
fn b1_can_read_wants_id3_or_two_consistent_frames() {
    let f = Mp3AudioFormat::new();
    assert!(f.can_read(&id3v2(3, 20)));
    assert!(f.can_read(&silent_frames(V1_STEREO, 2)));
    assert!(f.can_read(STEREO_44K) && f.can_read(MONO_22K) && f.can_read(MONO_8K));
    // One sync alone is not enough: the second header is missing, or disagrees.
    let mut one = silent_frame(V1_STEREO);
    one.extend([0u8; 8]);
    assert!(!f.can_read(&one));
    let mut mixed = silent_frame(V1_STEREO);
    mixed.extend(silent_frame(V1_48K));
    assert!(!f.can_read(&mixed));
    assert!(f.can_read(&V1_STEREO.header));
    for bad in [
        &b"RIFF....WAVE"[..],
        b"fLaC",
        b"",
        &[0xFF, 0xFB],
        &[0xFF, 0xFF, 0xFF, 0xFF],
    ] {
        assert!(!f.can_read(bad));
    }
    assert!(!f.can_read(&[0xFF, 0xFD, 0x90, 0x00]));
}

#[test]
fn b2_decodes_every_corpus_file() {
    for (bytes, rate, channels, kind) in [
        (STEREO_44K, 44_100.0, 2, "MPEG-1"),
        (MONO_22K, 22_050.0, 1, "MPEG-2"),
        (MONO_8K, 8_000.0, 1, "MPEG-2.5"),
    ] {
        let mut r = open(bytes.to_vec()).unwrap_or_else(|e| panic!("{kind}: {e}"));
        assert_eq!(
            (r.spec().sample_rate(), r.spec().channel_count()),
            (rate, channels),
            "{kind}"
        );
        let len = r.length();
        assert!(len >= (rate as u64), "{kind}: {len}");
        let all = read_f32(&mut *r, 0, len as usize).unwrap();
        let peak = all.iter().flatten().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(peak > 0.1 && peak < 1.0, "{kind}: peak {peak}");
        assert!(all.iter().flatten().all(|v| v.is_finite()));
    }
}

#[test]
fn b2_length_from_xing_info_vbri_or_scan() {
    let frames = 7usize;
    let body = silent_frames(V1_STEREO, frames);
    let spf = 1152u64;
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("scan", body.clone()),
        (
            "xing",
            [xing_frame(V1_STEREO, b"Xing", frames as u32), body.clone()].concat(),
        ),
        (
            "info",
            [xing_frame(V1_STEREO, b"Info", frames as u32), body.clone()].concat(),
        ),
        (
            "vbri",
            [vbri_frame(V1_STEREO, frames as u32), body.clone()].concat(),
        ),
        ("id3v2.3", [id3v2(3, 100), body.clone()].concat()),
        ("id3v2.4 footer", {
            let mut t = id3v2(4, 30);
            t[5] |= 0x10;
            t.extend([0u8; 10]);
            [t, body.clone()].concat()
        }),
    ];
    for (name, bytes) in cases {
        let r = open(bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(r.length(), frames as u64 * spf, "{name}");
    }
}

#[test]
fn b2_declared_count_is_clamped_to_the_frames_present() {
    let bytes = [
        xing_frame(V1_STEREO, b"Xing", 1000),
        silent_frames(V1_STEREO, 4),
    ]
    .concat();
    assert_eq!(open(bytes).unwrap().length(), 4 * 1152);
}

#[test]
fn b2_junk_between_frames_is_skipped() {
    let mut bytes = silent_frames(V1_STEREO, 3);
    bytes.extend([0x00, 0xFF, 0x12, 0x34, 0xFF, 0xE0, 0x55]);
    bytes.extend(silent_frames(V1_STEREO, 3));
    bytes.extend(b"TAG".iter().chain([0u8; 125].iter()));
    let mut r = open(bytes).unwrap();
    assert_eq!(r.length(), 6 * 1152);
    let all = read_f32(&mut *r, 0, 6 * 1152).unwrap();
    assert!(all.iter().flatten().all(|&v| v == 0.0));
}

#[test]
fn b2_every_mpeg_version_and_channel_mode() {
    for (shape, rate, channels) in [
        (V1_STEREO, 44_100.0, 2),
        (V1_48K, 48_000.0, 2),
        (V2_MONO, 22_050.0, 1),
        (V25_MONO, 8_000.0, 1),
    ] {
        let mut r = open(silent_frames(shape, 4)).unwrap();
        assert_eq!(
            (r.spec().sample_rate(), r.spec().channel_count()),
            (rate, channels)
        );
        assert_eq!(r.length(), 4 * shape.samples);
        let all = read_f32(&mut *r, 0, (4 * shape.samples) as usize).unwrap();
        assert!(all.iter().flatten().all(|&v| v == 0.0));
    }
}

#[test]
fn b2_no_frames_is_coded_0200() {
    for bytes in [vec![], vec![0u8; 5000], b"not an mp3 file at all".to_vec()] {
        let m = message(open(bytes));
        assert!(m.contains("SYRP-FORMAT-0200"), "{m}");
    }
    let mut lone = vec![0u8; 100];
    lone.extend(V1_STEREO.header);
    lone.extend([0u8; 40]);
    assert!(message(open(lone)).contains("0200"));
}

#[test]
fn b2_layers_one_and_two_are_unsupported_syrp_choice() {
    let mut frame = vec![0u8; 417];
    frame[..4].copy_from_slice(&[0xFF, 0xFD, 0x90, 0x40]); // Layer II header
    let m = message(open(frame.repeat(3)));
    assert!(m.contains("SYRP-FORMAT-0203"), "{m}");
}

#[test]
fn b2_free_format_is_unsupported_syrp_choice() {
    let mut frame = vec![0u8; 417];
    frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x00, 0x40]); // bitrate index 0
    let m = message(open(frame.repeat(3)));
    assert!(m.contains("SYRP-FORMAT-0201"), "{m}");
}

#[test]
fn b2_reads_past_the_end_are_errors_not_panics() {
    let mut r = open(silent_frames(V1_STEREO, 2)).unwrap();
    assert!(read_f32(&mut *r, 2000, 400).is_err());
    assert!(read_f32(&mut *r, u64::MAX - 10, 100).is_err());
}

#[test]
fn b2_error_codes_are_diagnostics() {
    use syrp_format_mp3::Mp3Error;
    assert_eq!(Mp3Error::NoFrames.code().as_str(), "SYRP-FORMAT-0200");
    let catalogue = include_str!("../../../../errors/format.toml");
    for n in 200..=208 {
        assert!(
            catalogue
                .lines()
                .any(|l| l == format!("code = \"SYRP-FORMAT-{n:04}\"")),
            "{n}"
        );
    }
}
#[test]
fn b2_truncated_last_frame_is_dropped() {
    let mut bytes = silent_frames(V1_STEREO, 5);
    bytes.truncate(bytes.len() - 100);
    assert_eq!(open(bytes).unwrap().length(), 4 * 1152);
}

#[test]
fn b2_rate_change_is_unsupported_syrp_choice() {
    let bytes = [silent_frames(V1_STEREO, 3), silent_frames(V1_48K, 3)].concat();
    let m = message(open(bytes));
    assert!(m.contains("SYRP-FORMAT-0202"), "{m}");
}

#[test]
fn b2_f64_reads_match_f32() {
    use syrp_audio_api::AudioBlockMut;
    use syrp_format_api::AnyBlockMut;
    let mut r = open(STEREO_44K.to_vec()).unwrap();
    let a = read_f32(&mut *r, 3000, 2000).unwrap();
    let mut data = vec![0.0f64; 4000];
    r.read_samples(
        AnyBlockMut::F64(AudioBlockMut::new(&mut data, 2, 2000, 2000).unwrap()),
        3000,
    )
    .unwrap();
    for ch in 0..2 {
        for i in 0..2000 {
            assert_eq!(data[ch * 2000 + i], f64::from(a[ch][i]));
        }
    }
}

#[test]
fn b2_encoder_delay_is_not_trimmed_syrp_choice() {
    // An Info frame with a LAME extension (delay 576, padding 1000) that declares 5 frames.
    let mut info = xing_frame(V1_STEREO, b"Info", 5);
    let at = 4 + V1_STEREO.side_info;
    info[at + 4..at + 8].copy_from_slice(&0xFu32.to_be_bytes());
    info[at + 120..at + 129].copy_from_slice(b"LAME3.100");
    info[at + 141..at + 144].copy_from_slice(&[0x24, 0x03, 0xE8]);
    let r = open([info, silent_frames(V1_STEREO, 5)].concat()).unwrap();
    assert_eq!(r.length(), 5 * 1152, "delay and padding are not subtracted");
}
