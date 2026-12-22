// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1 and B2 tests. Streams come from `vorbis_rs` (the B4 encoder's library) or are rebuilt
//! from RFC 3533's page layout; nothing is copied from elsewhere.

use std::io::Cursor;
use std::num::{NonZeroU8, NonZeroU32};

use syrp_audio_api::{AudioBlockMut, ChannelSet};
use syrp_format_api::{AudioFormat, AudioReader, FormatError, SampleKind};
use vorbis_rs::VorbisEncoderBuilder;

use crate::{OggVorbisAudioFormat, reader::OggReader};

/// A ramp-and-sine signal that differs per channel, `frames` long.
fn signal(channels: usize, frames: usize) -> Vec<Vec<f32>> {
    (0..channels)
        .map(|c| {
            (0..frames)
                .map(|i| 0.4 * ((i as f32) * 0.05 * (c + 1) as f32).sin())
                .collect()
        })
        .collect()
}

fn encode(rate: u32, channels: usize, frames: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = VorbisEncoderBuilder::new_with_serial(
        NonZeroU32::new(rate).unwrap(),
        NonZeroU8::new(channels as u8).unwrap(),
        &mut out,
        7,
    )
    .minimum_page_data_size(Some(400))
    .build()
    .unwrap();
    enc.encode_audio_block(signal(channels, frames)).unwrap();
    enc.finish().unwrap();
    out
}

fn open(bytes: Vec<u8>) -> Result<Box<dyn AudioReader>, FormatError> {
    OggVorbisAudioFormat::new().create_reader(Box::new(Cursor::new(bytes)))
}

fn read(r: &mut dyn AudioReader, start: i64, frames: usize) -> Vec<f32> {
    let ch = r.spec().channel_count();
    let mut buf = vec![0.0f32; ch * frames];
    r.read(
        AudioBlockMut::new(&mut buf, ch, frames, frames)
            .unwrap()
            .into(),
        start,
    )
    .unwrap();
    buf
}

#[test]
fn b1_name_extensions_and_writer_lists() {
    let f = OggVorbisAudioFormat::new();
    assert_eq!(
        (f.name(), f.file_extensions()),
        ("Ogg-Vorbis file", &["ogg", "oga"][..])
    );
    assert!(f.matches_extension("a.OGA") && !f.matches_extension("a.opus"));
    assert!(f.sample_rates().windows(2).all(|w| w[0] < w[1]) && f.bit_depths().contains(&32));
}

#[test]
fn b1_can_read_accepts_only_vorbis_streams() {
    let f = OggVorbisAudioFormat::new();
    let ogg = encode(44_100, 2, 4000);
    assert!(f.can_read(&ogg[..64]) && f.can_read(&ogg));
    // A first page that starts a stream but carries Opus or FLAC.
    let page = |payload: &[u8]| {
        let mut p = b"OggS\0\x02".to_vec();
        p.extend([0; 20]);
        p.push(1);
        p.push(payload.len() as u8);
        p.extend(payload);
        p
    };
    assert!(f.can_read(&page(b"\x01vorbis....")));
    assert!(!f.can_read(&page(b"OpusHead\x01\x02")));
    assert!(!f.can_read(&page(b"\x7fFLAC\x01\0\0\0")));
    // No beginning-of-stream flag, truncated, empty, other formats.
    let mut cont = page(b"\x01vorbis....");
    cont[5] = 0;
    for bad in [&cont[..], &ogg[..30], b"", b"OggS", b"RIFF....WAVE"] {
        assert!(!f.can_read(bad), "{bad:?}");
    }
}

#[test]
fn b2_spec_maps_vorbis_channel_order_to_canonical_layouts() {
    for (n, set) in [
        (1, ChannelSet::mono()),
        (2, ChannelSet::stereo()),
        (3, ChannelSet::lcr()),
        (4, ChannelSet::quadraphonic()),
        (5, ChannelSet::surround_5_0()),
        (6, ChannelSet::surround_5_1()),
        (7, ChannelSet::surround_6_1()),
        (8, ChannelSet::surround_7_1()),
        (9, ChannelSet::discrete(9)),
    ] {
        let r = open(encode(48_000, n, 3000)).unwrap();
        assert_eq!(
            (r.spec().sample_rate(), r.spec().channels()),
            (48_000.0, set),
            "{n}"
        );
    }
}

#[test]
fn b2_bits_and_kind_are_float32_syrp_choice() {
    let r = open(encode(44_100, 2, 3000)).unwrap();
    assert_eq!(
        (r.spec().bits_per_sample(), r.spec().sample_kind()),
        (32, SampleKind::Float)
    );
}

#[test]
fn b2_length_is_last_granule_minus_first() {
    for frames in [1, 1000, 4097, 100_000] {
        assert_eq!(
            open(encode(44_100, 2, frames)).unwrap().length(),
            frames as u64,
            "{frames}"
        );
    }
}

#[test]
fn b2_decoded_samples_follow_the_encoded_signal() {
    let sig = signal(2, 50_000);
    let mut r = open(encode(44_100, 2, 50_000)).unwrap();
    let got = read(&mut *r, 0, 50_000);
    // Skip the codec's start-up and tail; a lossy codec keeps the waveform within a few percent.
    let err: f32 = (1000..49_000)
        .map(|i| (got[i] - sig[0][i]).abs())
        .fold(0.0, f32::max);
    assert!(err < 0.05, "{err}");
}

#[test]
fn b2_forward_reads_decode_each_packet_once() {
    let mut r = OggReader::open(Box::new(Cursor::new(encode(44_100, 1, 200_000)))).unwrap();
    let opened = r.packets_decoded();
    let mut buf = vec![0.0f32; 1000];
    for start in (0..200_000).step_by(1000) {
        r.read_range(
            &mut AudioBlockMut::new(&mut buf, 1, 1000, 1000).unwrap().into(),
            start,
        )
        .unwrap();
    }
    // Opening decoded the first page; the rest is each packet once, and the file holds
    // about 200,000 / 1024 packets at the encoder's long block size.
    let total = r.packets_decoded();
    assert!(total > opened && total < 200_000 / 128, "{total}");
}

#[test]
fn b2_malformed_input_gives_codes_in_the_reserved_range() {
    let good = encode(44_100, 2, 20_000);
    let mut bad_crc = good.clone();
    bad_crc[30] ^= 1;
    let cases = [
        ("0100", b"RIFF....WAVE".to_vec()),
        ("0102", good[..40].to_vec()),
        ("0101", bad_crc),
    ];
    for (want, bytes) in cases {
        let e = open(bytes).err().unwrap().to_string();
        assert!(e.contains(&format!("SYRP-FORMAT-{want}")), "{e}");
    }
}
