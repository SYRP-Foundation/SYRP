// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1 tests, and tests of the page layer. Pages are built from RFC 3533's layout.

use std::io::{Cursor, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex};

use std::num::{NonZeroU8, NonZeroU32};
use syrp_error::Diagnostic;

use syrp_audio_api::{AudioBlock, AudioBlockMut, ChannelSet};
use syrp_format_api::{
    AudioFormat, AudioReader, AudioSpec, FormatError, MetadataItem, ReadSeek, SampleKind, Tag,
    WriterOptions,
};
use vorbis_rs::VorbisEncoderBuilder;

use crate::OggError;
use crate::OggVorbisAudioFormat;
use crate::page::{Assembler, FLAG_BOS, FLAG_CONTINUED, FLAG_EOS, find_page, head_at, read_page};
use crate::reader::OggReader;

/// RFC 3533's checksum, written out here from the RFC rather than reusing the crate's.
fn crc(p: &[u8]) -> u32 {
    p.iter().fold(0u32, |mut c, &b| {
        c ^= u32::from(b) << 24;
        for _ in 0..8 {
            c = if c >> 31 == 1 {
                (c << 1) ^ 0x04C1_1DB7
            } else {
                c << 1
            };
        }
        c
    })
}

/// An Ogg page holding `packets` (each under 255 bytes), checksummed.
fn page(flags: u8, granule: i64, seq: u32, packets: &[&[u8]]) -> Vec<u8> {
    let mut p = b"OggS\0".to_vec();
    p.push(flags);
    p.extend(granule.to_le_bytes());
    p.extend(7u32.to_le_bytes());
    p.extend(seq.to_le_bytes());
    p.extend([0; 4]);
    p.push(packets.len() as u8);
    p.extend(packets.iter().map(|k| k.len() as u8));
    p.extend(packets.iter().flat_map(|k| k.iter().copied()));
    let crc = crc(&p);
    p[22..26].copy_from_slice(&crc.to_le_bytes());
    p
}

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

/// Pages of `bytes`: header fields plus the raw page.
fn pages(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let n = usize::from(bytes[at + 26]);
        let body: usize = bytes[at + 27..at + 27 + n]
            .iter()
            .map(|&b| usize::from(b))
            .sum();
        out.push(bytes[at..at + 27 + n + body].to_vec());
        at += 27 + n + body;
    }
    out
}

/// Rewrites a page's checksum after the caller changed its fields.
fn seal(mut p: Vec<u8>) -> Vec<u8> {
    p[22..26].fill(0);
    let c = crc(&p);
    p[22..26].copy_from_slice(&c.to_le_bytes());
    p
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

fn code(e: FormatError) -> String {
    let s = e.to_string();
    let at = s.find("SYRP-FORMAT-").unwrap_or_default();
    s[at..].chars().take(16).collect()
}

fn source(bytes: Vec<u8>) -> Box<dyn ReadSeek> {
    Box::new(Cursor::new(bytes))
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
    let vorbis = page(FLAG_BOS, 0, 0, &[b"\x01vorbis\0\0\0\0"]);
    assert!(f.can_read(&vorbis) && f.can_read(&[&vorbis[..], &[0; 100]].concat()));
    // Streams that start with an Opus or FLAC identification packet, or without the
    // beginning-of-stream flag, and short or foreign input.
    let opus = page(FLAG_BOS, 0, 0, &[b"OpusHead\x01\x02"]);
    let flac = page(FLAG_BOS, 0, 0, &[b"\x7fFLAC\x01\0\0\0"]);
    let middle = page(0, 0, 0, &[b"\x01vorbis\0\0\0\0"]);
    for bad in [
        &opus[..],
        &flac,
        &middle,
        &vorbis[..30],
        b"",
        b"OggS",
        b"RIFF....WAVE",
    ] {
        assert!(!f.can_read(bad), "{bad:?}");
    }
}

#[test]
fn b2_pages_parse_and_resynchronise() {
    let (a, b) = (
        page(FLAG_BOS, 0, 0, &[b"abc"]),
        page(FLAG_EOS, 1000, 1, &[b"de", b"f"]),
    );
    let bytes = [&b"junk OggS junk"[..], &a, &b].concat();
    let mut src = source(bytes.clone());
    let first = find_page(&mut *src, 0, bytes.len() as u64)
        .unwrap()
        .unwrap();
    assert_eq!((first.offset, first.flags, first.seq), (14, FLAG_BOS, 0));
    let second = head_at(&mut *src, first.end()).unwrap().unwrap();
    assert_eq!(
        (second.granule, second.serial, second.body_len()),
        (1000, 7, 3)
    );
    assert!(
        find_page(&mut *src, 14 + a.len() as u64 + 1, second.end())
            .unwrap()
            .is_none()
    );
    assert!(head_at(&mut *src, 3).unwrap().is_none());
}

#[test]
fn b2_checksum_and_length_are_checked() {
    let mut bytes = page(0, 5, 0, &[b"payload"]);
    let len = bytes.len() as u64;
    let head = head_at(&mut *source(bytes.clone()), 0).unwrap().unwrap();
    assert!(read_page(&mut *source(bytes.clone()), head, len).is_ok());
    assert!(matches!(
        read_page(&mut *source(bytes.clone()), head, len - 1),
        Err(OggError::Truncated)
    ));
    bytes[30] ^= 1;
    let err = read_page(&mut *source(bytes), head, len).err().unwrap();
    assert_eq!(err.code().as_str(), "SYRP-FORMAT-0101");
}

#[test]
fn b2_packets_continue_across_pages() {
    // A 255-byte segment does not end its packet, so the next page's continued flag finishes it.
    let long = [9u8; 255];
    let one = page(0, -1, 0, &[b"first", &long]);
    let two = page(FLAG_CONTINUED, 9, 1, &[b"tail", b"third"]);
    let read = |bytes: &[u8]| {
        let head = head_at(&mut *source(bytes.to_vec()), 0).unwrap().unwrap();
        read_page(&mut *source(bytes.to_vec()), head, bytes.len() as u64).unwrap()
    };
    let mut asm = Assembler::default();
    assert_eq!(asm.push(&read(&one), true).unwrap(), [b"first".to_vec()]);
    assert!(asm.has_partial());
    let done = asm.push(&read(&two), false).unwrap();
    assert_eq!(
        (done[0].len(), &done[0][254..], &done[1][..]),
        (259, &b"\x09tail"[..], &b"third"[..])
    );
    // A page that continues a packet the assembler never saw drops that fragment.
    let mut fresh = Assembler::default();
    assert_eq!(fresh.push(&read(&two), true).unwrap(), [b"third".to_vec()]);
    assert!(!fresh.has_partial());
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
    let mut again = OggReader::open(Box::new(Cursor::new(encode(44_100, 1, 200_000)))).unwrap();
    again
        .read_range(
            &mut AudioBlockMut::new(&mut buf, 1, 1000, 1000).unwrap().into(),
            199_000,
        )
        .unwrap();
    assert!(
        again.packets_decoded() < total / 4,
        "a seek decodes only a page or two"
    );
}

#[test]
fn b2_seeks_are_exact() {
    let mut r = open(encode(44_100, 2, 300_000)).unwrap();
    let whole = read(&mut *r, 0, 300_000);
    for start in [299_000usize, 150_001, 4096, 0, 123_456, 70_000, 1, 299_990] {
        let n = 1500.min(300_000 - start);
        let part = read(&mut *r, start as i64, n);
        for ch in 0..2 {
            assert_eq!(
                part[ch * n..(ch + 1) * n],
                whole[ch * 300_000 + start..ch * 300_000 + start + n],
                "{start}"
            );
        }
    }
}

#[test]
fn b2_nonzero_starting_granule_is_subtracted() {
    let bytes = encode(44_100, 1, 40_000);
    let mut whole = open(bytes.clone()).unwrap();
    let want = read(&mut *whole, 0, 40_000);
    // Shift every audio page's granule position by 5,000 frames (an excerpt of a longer stream).
    let shifted: Vec<u8> = pages(&bytes)
        .into_iter()
        .enumerate()
        .flat_map(|(i, mut p)| {
            let g = i64::from_le_bytes(p[6..14].try_into().unwrap());
            if i >= 2 && g > 0 {
                p[6..14].copy_from_slice(&(g + 5_000).to_le_bytes());
                p = seal(p);
            }
            p
        })
        .collect();
    let mut r = open(shifted).unwrap();
    assert_eq!(r.length(), 40_000);
    assert_eq!(read(&mut *r, 0, 40_000), want);
    assert_eq!(read(&mut *r, 30_000, 100), want[30_000..30_100]);
}

#[test]
fn b2_missing_end_of_stream_flag_still_gives_the_length() {
    let bytes = encode(44_100, 1, 20_000);
    let mut ps = pages(&bytes);
    let last = ps.pop().unwrap();
    assert!(last[5] & FLAG_EOS != 0);
    let mut last = last;
    last[5] &= !FLAG_EOS;
    ps.push(seal(last));
    let r = open(ps.concat()).unwrap();
    assert_eq!(r.length(), 20_000);
}

#[test]
fn b2_lost_page_is_a_coded_error() {
    let bytes = encode(44_100, 1, 200_000);
    let mut ps = pages(&bytes);
    assert!(ps.len() > 6);
    ps.remove(4);
    let mut r = open(ps.concat()).unwrap();
    let mut buf = vec![0.0f32; 200_000];
    let err = r
        .read(
            AudioBlockMut::new(&mut buf, 1, 200_000, 200_000)
                .unwrap()
                .into(),
            0,
        )
        .unwrap_err();
    assert_eq!(code(err), "SYRP-FORMAT-0107");
}

#[test]
fn b2_chained_streams_read_the_first_only_syrp_choice() {
    let first = encode(44_100, 1, 30_000);
    let mut second = encode(44_100, 1, 10_000);
    // A different serial number, so the pages are a second logical stream.
    second = pages(&second)
        .into_iter()
        .flat_map(|mut p| {
            p[14..18].copy_from_slice(&9u32.to_le_bytes());
            seal(p)
        })
        .collect();
    let r = open([first.clone(), second].concat()).unwrap();
    assert_eq!(r.length(), 30_000);
}

#[test]
fn b2_six_channels_are_reordered_to_the_canonical_order() {
    // Vorbis order is L C R Ls Rs LFE; canonical is L R C LFE Ls Rs.
    let sig = signal(6, 6000);
    let mut r = open(encode(44_100, 6, 6000)).unwrap();
    let got = read(&mut *r, 0, 6000);
    let corr = |ch: usize, v: usize| {
        (1000..5000)
            .map(|i| got[ch * 6000 + i] * sig[v][i])
            .sum::<f32>()
            / (1000..5000).map(|i| sig[v][i] * sig[v][i]).sum::<f32>()
    };
    // The encoder low-passes the LFE channel, so the 2 kHz test tone vanishes there: the one
    // silent canonical channel must be the LFE one.
    let energy = |ch: usize| {
        got[ch * 6000..(ch + 1) * 6000]
            .iter()
            .map(|v| v * v)
            .sum::<f32>()
    };
    assert!(
        energy(3) < 1e-2 * energy(0),
        "{:?}",
        (0..6).map(energy).collect::<Vec<_>>()
    );
    for (canon, vorbis) in [(0, 0), (1, 2), (2, 1), (4, 3), (5, 4)] {
        assert!(
            corr(canon, vorbis) > 0.8,
            "channel {canon}: {}",
            corr(canon, vorbis)
        );
    }
}

#[test]
fn b2_corrupt_input_gives_codes_in_the_reserved_range() {
    let good = encode(44_100, 2, 20_000);
    let mut flipped = good.clone();
    flipped[good.len() / 2] ^= 0x55;
    let cases: [(&str, Vec<u8>); 5] = [
        ("SYRP-FORMAT-0100", b"RIFF....WAVE".to_vec()),
        ("SYRP-FORMAT-0102", good[..good.len() / 3].to_vec()),
        ("SYRP-FORMAT-0101", {
            let mut bad = good.clone();
            bad[30] ^= 1; // inside the first page's body: checksum mismatch
            bad
        }),
        ("SYRP-FORMAT-0102", good[..40].to_vec()),
        ("SYRP-FORMAT-0100", Vec::new()),
    ];
    for (want, bytes) in cases {
        let got = open(bytes).err().map(code);
        assert_eq!(got.as_deref(), Some(want));
    }
    // A flipped byte in the audio never panics: the read fails with a coded error or succeeds.
    if let Ok(mut r) = open(flipped) {
        let mut buf = vec![0.0f32; 40_000];
        if let Err(e) = r.read(
            AudioBlockMut::new(&mut buf, 2, 20_000, 20_000)
                .unwrap()
                .into(),
            0,
        ) {
            assert!(code(e).starts_with("SYRP-FORMAT-01"));
        }
    }
}

#[test]
fn b2_every_error_code_is_in_the_reserved_range() {
    let errors = [
        OggError::NotOggVorbis,
        OggError::BadPage,
        OggError::Truncated,
        OggError::NoLength,
        OggError::BadGranule,
        OggError::LostPage,
        OggError::BadPacket,
        OggError::OutOfMemory,
        OggError::BadHeader { reason: "x" },
        OggError::Unsupported { reason: "x" },
    ];
    for e in errors {
        assert!(("SYRP-FORMAT-0100"..="SYRP-FORMAT-0149").contains(&e.code().as_str()));
    }
}

/// A sink the test can look into while the writer owns it.
#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);

impl Write for Sink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Seek for Sink {
    fn seek(&mut self, _: SeekFrom) -> std::io::Result<u64> {
        Ok(0)
    }
}

fn spec(rate: f64, channels: ChannelSet) -> AudioSpec {
    AudioSpec::new(rate, channels, 32, SampleKind::Float).unwrap()
}

/// Writes `data` (planar) in blocks of `block` frames and returns the file. (The binding keeps
/// the mutex guard from outliving the sink.)
#[allow(clippy::let_and_return)]
fn write_ogg(options: &WriterOptions, data: &[Vec<f32>], block: usize) -> Vec<u8> {
    let sink = Sink::default();
    let mut w = OggVorbisAudioFormat::new()
        .create_writer(Box::new(sink.clone()), options)
        .unwrap();
    let frames = data[0].len();
    for from in (0..frames).step_by(block) {
        let n = block.min(frames - from);
        let flat: Vec<f32> = data
            .iter()
            .flat_map(|c| c[from..from + n].iter().copied())
            .collect();
        w.write(AudioBlock::new(&flat, data.len(), n, n).unwrap().into())
            .unwrap();
    }
    w.finish().unwrap();
    let bytes = sink.0.lock().unwrap().clone();
    bytes
}

fn encode_with_tags(fields: &[(&str, &str)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut builder = VorbisEncoderBuilder::new_with_serial(
        NonZeroU32::new(44_100).unwrap(),
        NonZeroU8::new(1).unwrap(),
        &mut out,
        3,
    );
    builder.comment_tags(fields.iter().copied()).unwrap();
    let mut enc = builder.build().unwrap();
    enc.encode_audio_block(signal(1, 2000)).unwrap();
    enc.finish().unwrap();
    out
}

fn tags_of(bytes: Vec<u8>) -> Vec<(Tag, String)> {
    let r = open(bytes).unwrap();
    let items = r.metadata().items();
    assert!(matches!(&items[0], MetadataItem::Other(n, v) if n == "vendor" && !v.is_empty()));
    items
        .iter()
        .filter_map(|i| match i {
            MetadataItem::Tag(t, v) => Some((t.clone(), v.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn b3_fields_map_to_tags_case_insensitively_in_file_order() {
    let got = tags_of(encode_with_tags(&[
        ("title", "T"),
        ("ARTIST", "A"),
        ("Description", "D"),
        ("MyKey", "k1"),
        ("genre", "G"),
        ("mykey", "k2"),
        ("TrackNumber", "3/12"),
    ]));
    let custom = |n: &str| Tag::Custom(n.into());
    let want = [
        (Tag::Title, "T"),
        (Tag::Artist, "A"),
        (Tag::Comment, "D"),
        (custom("MyKey"), "k1"),
        (Tag::Genre, "G"),
        (custom("mykey"), "k2"),
        (Tag::TrackNumber, "3/12"),
    ];
    assert_eq!(got, want.map(|(t, v)| (t, v.to_owned())));
}

#[test]
fn b3_every_tag_round_trips_through_the_writer() {
    let all = [
        (Tag::Title, "Song"),
        (Tag::Artist, "Someone"),
        (Tag::Album, "Record"),
        (Tag::Genre, "Noise"),
        (Tag::Date, "2026-12-22"),
        (Tag::Comment, "hello = world"),
        (Tag::TrackNumber, "3/12"),
        (Tag::Copyright, "(c) nobody"),
        (Tag::Encoder, "tests"),
        (Tag::Custom("X-Mood".into()), "grüße"),
    ];
    let mut meta = syrp_format_api::Metadata::new();
    for (t, v) in &all {
        meta.push(MetadataItem::Tag(t.clone(), (*v).into()));
    }
    let options = WriterOptions::new(spec(44_100.0, ChannelSet::mono())).with_metadata(meta);
    let got = tags_of(write_ogg(&options, &signal(1, 3000), 1000));
    assert_eq!(got, all.map(|(t, v)| (t, v.to_owned())));
}

#[test]
fn b4_custom_tags_vorbis_cannot_hold_are_skipped_syrp_choice() {
    let mut meta = syrp_format_api::Metadata::new();
    for name in ["", "A=B", "näme", "tab\t"] {
        meta.push(MetadataItem::Tag(Tag::Custom(name.into()), "v".into()));
    }
    meta.push(MetadataItem::Tag(Tag::Title, "kept".into()));
    let options = WriterOptions::new(spec(44_100.0, ChannelSet::mono())).with_metadata(meta);
    assert_eq!(
        tags_of(write_ogg(&options, &signal(1, 3000), 3000)),
        [(Tag::Title, "kept".into())]
    );
}

#[test]
fn b4_equal_input_gives_equal_bytes_with_the_default_serial() {
    let options = WriterOptions::new(spec(48_000.0, ChannelSet::stereo()));
    let (a, b) = (
        write_ogg(&options, &signal(2, 9000), 1500),
        write_ogg(&options, &signal(2, 9000), 1500),
    );
    assert_eq!(a, b);
    assert_eq!(
        u32::from_le_bytes(a[14..18].try_into().unwrap()),
        0x5359_5250
    );
}

#[test]
fn b4_written_frame_count_and_f64_input_round_trip() {
    let options = WriterOptions::new(spec(44_100.0, ChannelSet::stereo()));
    let r = open(write_ogg(&options, &signal(2, 12_345), 1000)).unwrap();
    assert_eq!((r.length(), r.spec().channel_count()), (12_345, 2));
    let sink = Sink::default();
    let mut w = OggVorbisAudioFormat::new()
        .create_writer(Box::new(sink.clone()), &options)
        .unwrap();
    let wide = vec![0.25f64; 2 * 5000];
    w.write(AudioBlock::new(&wide, 2, 5000, 5000).unwrap().into())
        .unwrap();
    w.finish().unwrap();
    let bytes = sink.0.lock().unwrap().clone();
    assert_eq!(open(bytes).unwrap().length(), 5000);
}

#[test]
fn b4_pages_reach_the_sink_as_blocks_arrive() {
    let options = WriterOptions::new(spec(44_100.0, ChannelSet::mono()));
    let sink = Sink::default();
    let mut w = OggVorbisAudioFormat::new()
        .create_writer(Box::new(sink.clone()), &options)
        .unwrap();
    let before = sink.0.lock().unwrap().len();
    let noise: Vec<f32> = (0..44_100u32)
        .map(|i| ((i.wrapping_mul(2_654_435_761) >> 8) as f32 / 8_388_608.0) - 1.0)
        .collect();
    for _ in 0..4 {
        w.write(AudioBlock::new(&noise, 1, 44_100, 44_100).unwrap().into())
            .unwrap();
    }
    assert!(
        sink.0.lock().unwrap().len() > before + 20_000,
        "audio pages are written before finish"
    );
    w.finish().unwrap();
}

#[test]
fn b4_unsupported_specs_are_refused_before_any_byte() {
    let f = OggVorbisAudioFormat::new();
    let sink = Sink::default();
    for bad in [
        spec(44_100.0, ChannelSet::discrete(9)),
        spec(7_000.0, ChannelSet::mono()),
    ] {
        let err = f
            .create_writer(Box::new(sink.clone()), &WriterOptions::new(bad))
            .err()
            .unwrap();
        assert!(err.to_string().contains("SYRP-FORMAT-0104"), "{err}");
    }
    assert!(sink.0.lock().unwrap().is_empty());
}

#[test]
fn b4_quality_index_is_checked_and_defaults_to_the_documented_one() {
    let f = OggVorbisAudioFormat::new();
    let base = WriterOptions::new(spec(44_100.0, ChannelSet::mono()));
    let sink = || Box::new(Sink::default());
    assert!(f.create_writer(sink(), &base).is_ok());
    assert!(
        f.create_writer(sink(), &base.clone().with_quality(11))
            .is_ok()
    );
    let err = f
        .create_writer(sink(), &base.with_quality(12))
        .err()
        .unwrap();
    assert!(err.to_string().contains("SYRP-FORMAT-0110"), "{err}");
    assert_eq!(OggVorbisAudioFormat::quality_options().len(), 12);
}

#[test]
fn b4_channels_are_written_in_vorbis_order() {
    // The canonical 5.1 order is L R C LFE Ls Rs; a tone only on C must come back only on C.
    let mut data = vec![vec![0.0f32; 8000]; 6];
    data[2] = signal(1, 8000).remove(0);
    let options = WriterOptions::new(spec(44_100.0, ChannelSet::surround_5_1()));
    let mut r = open(write_ogg(&options, &data, 2000)).unwrap();
    let got = read(&mut *r, 0, 8000);
    let energy = |ch: usize| {
        got[ch * 8000..(ch + 1) * 8000]
            .iter()
            .map(|v| v * v)
            .sum::<f32>()
    };
    assert!(energy(2) > 100.0 * (0..6).filter(|&c| c != 2).map(energy).sum::<f32>());
}

#[test]
fn b4_non_finite_samples_become_silence() {
    let options = WriterOptions::new(spec(44_100.0, ChannelSet::mono()));
    let bad = vec![vec![f32::NAN; 3000]];
    let mut r = open(write_ogg(&options, &bad, 3000)).unwrap();
    assert!(read(&mut *r, 0, 3000).iter().all(|v| v.abs() < 1e-3));
}

#[test]
fn b2_header_counts_the_header_cannot_hold_are_refused() {
    // `lewton` would reserve memory from these counts before reading the data they promise.
    let good = encode(44_100, 1, 3000);
    let find = |magic: &[u8]| good.windows(7).position(|w| w == magic).unwrap();
    let (comment, setup) = (find(b"\x03vorbis"), find(b"\x05vorbis"));
    // The top byte of the vendor length; the top byte of the first codebook's entry count.
    for (at, what) in [
        (comment + 10, "vendor length"),
        (setup + 15, "codebook entries"),
    ] {
        let mut bad = good.clone();
        bad[at] = 0x7F;
        let bad: Vec<u8> = pages(&bad).into_iter().flat_map(seal).collect();
        let err = open(bad).err().unwrap().to_string();
        assert!(err.contains("SYRP-FORMAT-0103"), "{what}: {err}");
    }
}
