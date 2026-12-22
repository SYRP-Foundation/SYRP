// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Test streams: libopus-encoded packets in Ogg pages built here from RFC 3533 and RFC 7845.

#![allow(dead_code)]

use opus_codec::multistream::{Mapping, MultistreamEncoder};
use opus_codec::types::{Application, Bitrate, SampleRate};
use syrp_format_api::{AnyBlockMut, AudioFormat, AudioReader};
use syrp_format_opus::OpusAudioFormat;

pub const FRAME: usize = 960;

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0u32;
    for &b in bytes {
        crc ^= u32::from(b) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04C1_1DB7
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// One Ogg page holding whole packets.
pub fn page(flags: u8, granule: u64, serial: u32, seq: u32, packets: &[Vec<u8>]) -> Vec<u8> {
    let (mut lacing, mut body) = (Vec::new(), Vec::new());
    for p in packets {
        lacing.extend(std::iter::repeat_n(255u8, p.len() / 255));
        lacing.push((p.len() % 255) as u8);
        body.extend_from_slice(p);
    }
    let mut out = b"OggS\0".to_vec();
    out.push(flags);
    out.extend_from_slice(&granule.to_le_bytes());
    out.extend_from_slice(&serial.to_le_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.push(lacing.len() as u8);
    out.extend_from_slice(&lacing);
    out.extend_from_slice(&body);
    let sum = crc32(&out);
    out[22..26].copy_from_slice(&sum.to_le_bytes());
    out
}

pub fn head(channels: u8, family: u8, table: &[u8], pre_skip: u16, gain: i16) -> Vec<u8> {
    let mut p = b"OpusHead\x01".to_vec();
    p.push(channels);
    p.extend_from_slice(&pre_skip.to_le_bytes());
    p.extend_from_slice(&44_100u32.to_le_bytes());
    p.extend_from_slice(&gain.to_le_bytes());
    p.push(family);
    p.extend_from_slice(table);
    p
}

pub fn tags() -> Vec<u8> {
    let mut t = b"OpusTags".to_vec();
    t.extend_from_slice(&4u32.to_le_bytes());
    t.extend_from_slice(b"test");
    t.extend_from_slice(&0u32.to_le_bytes());
    t
}

/// How to build a stream.
#[derive(Clone)]
pub struct Build {
    /// Channels, in the order the layout's encoder takes them (Vorbis order for family 1).
    pub channels: u8,
    pub family: u8,
    pub bitrate: i32,
    pub gain: i16,
    /// Granule position of the stream's first sample, added to every page's granule.
    pub start: u64,
    /// Packets per page.
    pub per_page: usize,
    pub eos: bool,
    /// A replacement `OpusTags` packet.
    pub tags: Option<Vec<u8>>,
}

impl Build {
    pub fn new(channels: u8) -> Self {
        Self {
            channels,
            family: if channels <= 2 { 0 } else { 1 },
            bitrate: 96_000,
            gain: 0,
            start: 0,
            per_page: 25,
            eos: true,
            tags: None,
        }
    }
}

/// An encoded stream and what it holds.
pub struct Built {
    pub bytes: Vec<u8>,
    /// Byte offsets of every page, in order.
    pub pages: Vec<usize>,
    pub pre_skip: u16,
    pub frames: usize,
}

const FAMILY1: [(u8, u8); 8] = [
    (1, 0),
    (1, 1),
    (2, 1),
    (2, 2),
    (3, 2),
    (4, 2),
    (5, 2),
    (5, 3),
];

/// Encodes `pcm` (one `Vec` per channel) and wraps it in Ogg pages.
pub fn build(pcm: &[Vec<f32>], b: &Build) -> Built {
    let n = pcm[0].len();
    let ch = usize::from(b.channels);
    let (mut enc, mapping, streams, coupled) = if b.family == 255 {
        let map: Vec<u8> = (0..b.channels).collect();
        let e = MultistreamEncoder::new(
            SampleRate::Hz48000,
            Application::Audio,
            Mapping {
                channels: b.channels,
                streams: b.channels,
                coupled_streams: 0,
                mapping: &map,
            },
        )
        .unwrap();
        (e, map, b.channels, 0)
    } else {
        let (e, map) = MultistreamEncoder::new_surround(
            SampleRate::Hz48000,
            b.channels,
            i32::from(b.family),
            Application::Audio,
        )
        .unwrap();
        let (s, c) = if b.family == 0 {
            (1, b.channels - 1)
        } else {
            FAMILY1[ch - 1]
        };
        (e, map, s, c)
    };
    enc.set_bitrate(Bitrate::Custom(b.bitrate)).unwrap();
    let pre_skip = enc.lookahead().unwrap() as u16;
    let packets_total = (n + usize::from(pre_skip)).div_ceil(FRAME);
    let mut packets = Vec::new();
    let mut out = vec![0u8; 8000];
    for k in 0..packets_total {
        let mut pcm_i = vec![0f32; FRAME * ch];
        for i in 0..FRAME {
            for c in 0..ch {
                pcm_i[i * ch + c] = pcm[c].get(k * FRAME + i).copied().unwrap_or(0.0);
            }
        }
        let len = enc.encode_float(&pcm_i, FRAME, &mut out).unwrap();
        packets.push(out[..len].to_vec());
    }
    let table: Vec<u8> = if b.family == 0 {
        Vec::new()
    } else {
        let mut t = vec![streams, coupled];
        t.extend_from_slice(&mapping);
        t
    };
    let serial = 0x5352_5950;
    let mut bytes = page(
        2,
        0,
        serial,
        0,
        &[head(b.channels, b.family, &table, pre_skip, b.gain)],
    );
    let mut pages = vec![0];
    pages.push(bytes.len());
    bytes.extend(page(
        0,
        0,
        serial,
        1,
        &[b.tags.clone().unwrap_or_else(tags)],
    ));
    let total = (n + usize::from(pre_skip)) as u64;
    for (i, chunk) in packets.chunks(b.per_page).enumerate() {
        let done = ((i * b.per_page + chunk.len()) * FRAME) as u64;
        let last = (i + 1) * b.per_page >= packets.len();
        let granule = b.start + done.min(total);
        let flags = if last && b.eos { 4 } else { 0 };
        pages.push(bytes.len());
        bytes.extend(page(flags, granule, serial, 2 + i as u32, chunk));
    }
    Built {
        bytes,
        pages,
        pre_skip,
        frames: n,
    }
}

pub fn reader(bytes: Vec<u8>) -> Box<dyn AudioReader> {
    OpusAudioFormat::new()
        .create_reader(Box::new(std::io::Cursor::new(bytes)))
        .unwrap()
}

/// Reads `frames` frames from `start` into one `Vec` per channel.
pub fn read(r: &mut dyn AudioReader, start: i64, frames: usize) -> Vec<Vec<f32>> {
    let ch = r.spec().channel_count();
    let mut data = vec![0f32; ch * frames];
    let block = syrp_audio_api::AudioBlockMut::new(&mut data, ch, frames, frames).unwrap();
    r.read(AnyBlockMut::F32(block), start).unwrap();
    data.chunks(frames).map(<[f32]>::to_vec).collect()
}

pub fn sine(freq: f32, amp: f32, n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| amp * (std::f32::consts::TAU * freq * i as f32 / 48_000.0).sin())
        .collect()
}

/// Signal-to-noise ratio of `got` against `want`, in dB.
pub fn snr(want: &[f32], got: &[f32]) -> f64 {
    let (mut s, mut e) = (0f64, 0f64);
    for (w, g) in want.iter().zip(got) {
        s += f64::from(*w).powi(2);
        e += f64::from(w - g).powi(2);
    }
    10.0 * (s / e.max(1e-20)).log10()
}

/// The code of the error `bytes` gives when opened or read.
pub fn open_code(bytes: Vec<u8>) -> String {
    use syrp_error::Diagnostic;
    let r = OpusAudioFormat::new().create_reader(Box::new(std::io::Cursor::new(bytes)));
    match r {
        Err(syrp_format_api::FormatError::InvalidData { reason, .. })
        | Err(syrp_format_api::FormatError::Unsupported { reason, .. }) => {
            reason.split(':').next().unwrap().to_owned()
        }
        Err(e) => e.code().as_str().to_owned(),
        Ok(_) => "ok".to_owned(),
    }
}

/// An in-memory output that stays readable after the writer is gone.
#[derive(Clone, Default)]
pub struct Sink(pub std::sync::Arc<std::sync::Mutex<std::io::Cursor<Vec<u8>>>>);

impl std::io::Write for Sink {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl std::io::Seek for Sink {
    fn seek(&mut self, p: std::io::SeekFrom) -> std::io::Result<u64> {
        self.0.lock().unwrap().seek(p)
    }
}

impl Sink {
    pub fn bytes(&self) -> Vec<u8> {
        self.0.lock().unwrap().get_ref().clone()
    }
}
