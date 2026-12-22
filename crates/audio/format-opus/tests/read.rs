// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2: reading Ogg Opus streams.

mod common;

use common::*;
use syrp_audio_api::ChannelSet;
use syrp_format_api::AudioFormat;

const N: usize = 48_000;

fn stereo() -> (Vec<Vec<f32>>, Built) {
    let pcm = vec![sine(440.0, 0.4, N), sine(660.0, 0.3, N)];
    let built = build(&pcm, &Build::new(2));
    (pcm, built)
}

#[test]
fn b2_reported_rate_is_48k_syrp_choice() {
    // The header says 44.1 kHz; the reader reports the decoded rate (Syrp's choice).
    let (_, built) = stereo();
    let r = reader(built.bytes);
    assert_eq!(r.spec().sample_rate(), 48_000.0);
    assert_eq!(r.spec().channels(), ChannelSet::stereo());
}

#[test]
fn b2_length_is_last_granule_less_pre_skip() {
    let (_, built) = stereo();
    assert!(built.pre_skip > 0);
    assert_eq!(reader(built.bytes).length(), N as u64);
}

#[test]
fn b2_decoded_audio_matches_the_input_after_pre_skip() {
    let (pcm, built) = stereo();
    let mut r = reader(built.bytes);
    let got = read(&mut *r, 0, N);
    for c in 0..2 {
        let s = snr(&pcm[c][2000..N - 2000], &got[c][2000..N - 2000]);
        assert!(s > 15.0, "channel {c}: {s} dB");
    }
}

#[test]
fn b2_output_gain_is_applied() {
    let pcm = vec![sine(440.0, 0.2, N)];
    let plain = build(&pcm, &Build::new(1));
    let loud = build(
        &pcm,
        &Build {
            gain: 1541,
            ..Build::new(1)
        },
    ); // +6.02 dB, Q7.8
    let a = read(&mut *reader(plain.bytes), 0, N);
    let b = read(&mut *reader(loud.bytes), 0, N);
    let ratio = b[0][5000..N - 5000].iter().map(|x| x.abs()).sum::<f32>()
        / a[0][5000..N - 5000].iter().map(|x| x.abs()).sum::<f32>();
    assert!((ratio - 2.0).abs() < 0.02, "{ratio}");
}

#[test]
fn b2_non_zero_starting_granule_shifts_the_start_not_the_length() {
    let pcm = vec![sine(440.0, 0.4, N)];
    let base = build(&pcm, &Build::new(1));
    let late = build(
        &pcm,
        &Build {
            start: 96_000,
            ..Build::new(1)
        },
    );
    let (mut a, mut b) = (reader(base.bytes), reader(late.bytes));
    assert_eq!(b.length(), N as u64);
    assert_eq!(read(&mut *a, 1000, 4000), read(&mut *b, 1000, 4000));
}

#[test]
fn b2_seeks_agree_with_a_long_read_within_lossy_decode() {
    let (_, built) = stereo();
    let mut long = reader(built.bytes.clone());
    let all = read(&mut *long, 0, N);
    let mut r = reader(built.bytes);
    for start in [45_000usize, 100, 30_017, 12_345, 20_000, 0, 5_000] {
        let got = read(&mut *r, start as i64, 2000);
        for c in 0..2 {
            let want = &all[c][start..start + 2000];
            let worst = want
                .iter()
                .zip(&got[c])
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f32::max);
            assert!(worst < 0.02, "start {start} ch {c}: {worst}");
        }
    }
}

#[test]
fn b2_reads_past_the_end_and_before_the_start_as_silence() {
    let (_, built) = stereo();
    let mut r = reader(built.bytes);
    let got = read(&mut *r, N as i64 - 100, 300);
    assert!(got[0][..100].iter().any(|&x| x != 0.0));
    assert!(got[0][100..].iter().all(|&x| x == 0.0));
    let got = read(&mut *r, -50, 100);
    assert!(got[0][..50].iter().all(|&x| x == 0.0));
}

#[test]
fn b2_family_1_five_one_lands_each_channel_in_its_speaker() {
    // Vorbis order: L, C, R, Ls, Rs, LFE.
    let freqs = [300.0f32, 500.0, 700.0, 900.0, 1100.0, 80.0];
    let pcm: Vec<Vec<f32>> = freqs.iter().map(|&f| sine(f, 0.3, N)).collect();
    let built = build(
        &pcm,
        &Build {
            bitrate: 256_000,
            ..Build::new(6)
        },
    );
    let mut r = reader(built.bytes);
    assert_eq!(r.spec().channels(), ChannelSet::surround_5_1());
    let got = read(&mut *r, 0, N);
    // Syrp order: L, R, C, LFE, Ls, Rs.
    let expect = [0usize, 2, 1, 5, 3, 4];
    for (syrp, &vorbis) in expect.iter().enumerate() {
        let best = (0..6)
            .max_by(|&a, &b| {
                let p = |f: f32| {
                    let (mut re, mut im) = (0f64, 0f64);
                    for (i, &x) in got[syrp][4000..40_000].iter().enumerate() {
                        let w = std::f64::consts::TAU * f64::from(f) * i as f64 / 48_000.0;
                        re += f64::from(x) * w.cos();
                        im += f64::from(x) * w.sin();
                    }
                    re * re + im * im
                };
                p(freqs[a]).total_cmp(&p(freqs[b]))
            })
            .unwrap();
        assert_eq!(best, vorbis, "syrp channel {syrp}");
    }
}

#[test]
fn b2_family_255_is_a_discrete_layout() {
    let pcm: Vec<Vec<f32>> = (0..3)
        .map(|i| sine(400.0 + 200.0 * i as f32, 0.3, 9600))
        .collect();
    let built = build(
        &pcm,
        &Build {
            family: 255,
            ..Build::new(3)
        },
    );
    let r = reader(built.bytes);
    assert_eq!(r.spec().channels(), ChannelSet::discrete(3));
    assert_eq!(r.length(), 9600);
}

#[test]
fn b2_a_lost_page_is_concealed_and_the_length_is_unchanged() {
    let pcm = vec![sine(440.0, 0.4, N)];
    let built = build(
        &pcm,
        &Build {
            per_page: 10,
            ..Build::new(1)
        },
    );
    let mut bytes = built.bytes.clone();
    // Drop the fourth page (audio page 2): 10 packets = 200 ms.
    let (from, to) = (built.pages[4], built.pages[5]);
    bytes.drain(from..to);
    let mut r = reader(bytes);
    assert_eq!(r.length(), N as u64);
    let got = read(&mut *r, 0, N);
    let clean = read(&mut *reader(built.bytes), 0, N);
    // The lost 200 ms is concealed, not left empty.
    assert!(got[0][19_200..19_800].iter().any(|&x| x != 0.0));
    // Before the loss and well after it the audio is the original's.
    assert!(snr(&clean[0][..8000], &got[0][..8000]) > 40.0);
    assert!(snr(&clean[0][32_000..N - 100], &got[0][32_000..N - 100]) > 40.0);
}

#[test]
fn b2_a_missing_end_flag_and_a_truncated_tail_still_read() {
    let pcm = vec![sine(440.0, 0.4, N)];
    let no_eos = build(
        &pcm,
        &Build {
            eos: false,
            ..Build::new(1)
        },
    );
    assert_eq!(reader(no_eos.bytes).length(), N as u64);
    let built = build(
        &pcm,
        &Build {
            per_page: 10,
            ..Build::new(1)
        },
    );
    let cut = built.bytes[..built.pages[built.pages.len() - 1] + 20].to_vec();
    let mut r = reader(cut);
    // The last page is gone: the length is the previous page's granule less the pre-skip.
    assert_eq!(
        r.length(),
        (built.pages.len() as u64 - 3) * 9600 - u64::from(built.pre_skip)
    );
    assert!(read(&mut *r, 0, 1000)[0].iter().any(|&x| x != 0.0));
}

#[test]
fn b2_malformed_input_gives_coded_errors() {
    let ok = build(&[sine(440.0, 0.4, 4800)], &Build::new(1)).bytes;
    assert_eq!(open_code(b"RIFFxxxxWAVE".to_vec()), "SYRP-FORMAT-0300");
    assert_eq!(open_code(Vec::new()), "SYRP-FORMAT-0300");
    assert_eq!(
        open_code(page(2, 0, 1, 0, &[b"\x01vorbis".to_vec()])),
        "SYRP-FORMAT-0300"
    );
    let bad_head = |h: Vec<u8>| {
        let mut b = page(2, 0, 1, 0, &[h]);
        b.extend(page(0, 0, 1, 1, &[tags()]));
        open_code(b)
    };
    assert_eq!(bad_head(head(0, 0, &[], 312, 0)), "SYRP-FORMAT-0301");
    assert_eq!(bad_head(head(2, 2, &[], 312, 0)), "SYRP-FORMAT-0302");
    // Head alone: no tags packet.
    assert_eq!(
        open_code(page(2, 0, 1, 0, &[head(1, 0, &[], 0, 0)])),
        "SYRP-FORMAT-0303"
    );
    // An audio packet with an impossible table of contents (code 1 with an odd payload that libopus refuses).
    let mut b = page(2, 0, 1, 0, &[head(1, 0, &[], 0, 0)]);
    b.extend(page(0, 0, 1, 1, &[tags()]));
    b.extend(page(4, 1920, 1, 2, &[vec![0xF9, 1, 2, 3]]));
    let mut r = syrp_format_opus::OpusAudioFormat::new()
        .create_reader(Box::new(std::io::Cursor::new(b)))
        .unwrap();
    let mut out = vec![0f32; 1920];
    let blk = syrp_audio_api::AudioBlockMut::new(&mut out, 1, 1920, 1920).unwrap();
    let err = r
        .read(syrp_format_api::AnyBlockMut::F32(blk), 0)
        .unwrap_err();
    assert!(err.to_string().contains("SYRP-FORMAT-0304"), "{err}");
    assert_eq!(open_code(ok), "ok");
}
