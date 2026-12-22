// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Streams built from the public MPEG audio frame layout. Silent Layer III frames have an all-zero
//! side-information block and decode to silence.
#![allow(dead_code)]

use std::io::Cursor;

use syrp_audio_api::AudioBlockMut;
use syrp_format_api::{AnyBlockMut, AudioFormat, AudioReader, FormatError};
use syrp_format_mp3::Mp3AudioFormat;

pub const STEREO_44K: &[u8] = include_bytes!("../corpus/stereo44k.mp3");
pub const MONO_22K: &[u8] = include_bytes!("../corpus/mono22k.mp3");
pub const MONO_8K: &[u8] = include_bytes!("../corpus/mono8k.mp3");

/// A frame shape: the four header bytes (padding bit clear) and the frame length they give.
#[derive(Clone, Copy)]
pub struct Shape {
    pub header: [u8; 4],
    pub len: usize,
    pub samples: u64,
    pub side_info: usize,
}

#[rustfmt::skip] // MPEG-1 Layer III, 44.1 kHz, 128 kbit/s, joint stereo.
pub const V1_STEREO: Shape = Shape { header: [0xFF, 0xFB, 0x90, 0x40], len: 417, samples: 1152, side_info: 32 };
#[rustfmt::skip] // MPEG-1 Layer III, 48 kHz, 128 kbit/s, joint stereo.
pub const V1_48K: Shape = Shape { header: [0xFF, 0xFB, 0x94, 0x40], len: 384, samples: 1152, side_info: 32 };
#[rustfmt::skip] // MPEG-2 Layer III, 22.05 kHz, 64 kbit/s, mono.
pub const V2_MONO: Shape = Shape { header: [0xFF, 0xF3, 0x80, 0xC0], len: 208, samples: 576, side_info: 9 };
#[rustfmt::skip] // MPEG-2.5 Layer III, 8 kHz, 16 kbit/s, mono.
pub const V25_MONO: Shape = Shape { header: [0xFF, 0xE3, 0x28, 0xC0], len: 144, samples: 576, side_info: 9 };

pub fn silent_frame(s: Shape) -> Vec<u8> {
    let mut f = vec![0u8; s.len];
    f[..4].copy_from_slice(&s.header);
    f
}

pub fn silent_frames(s: Shape, n: usize) -> Vec<u8> {
    (0..n).flat_map(|_| silent_frame(s)).collect()
}

/// A Xing (or Info) frame declaring `frames` audio frames.
pub fn xing_frame(s: Shape, tag: &[u8; 4], frames: u32) -> Vec<u8> {
    let mut f = silent_frame(s);
    let at = 4 + s.side_info;
    f[at..at + 4].copy_from_slice(tag);
    f[at + 4..at + 8].copy_from_slice(&1u32.to_be_bytes());
    f[at + 8..at + 12].copy_from_slice(&frames.to_be_bytes());
    f
}

/// A VBRI frame declaring `frames` audio frames (fixed layout, 32 bytes after the header).
pub fn vbri_frame(s: Shape, frames: u32) -> Vec<u8> {
    let mut f = silent_frame(s);
    f[36..40].copy_from_slice(b"VBRI");
    f[40..42].copy_from_slice(&1u16.to_be_bytes());
    f[50..54].copy_from_slice(&frames.to_be_bytes());
    f
}

/// An ID3v2 tag of the given major version holding `body_len` zero bytes.
pub fn id3v2(version: u8, body_len: usize) -> Vec<u8> {
    let mut t = vec![b'I', b'D', b'3', version, 0, 0];
    for shift in [21, 14, 7, 0] {
        t.push(((body_len >> shift) & 0x7F) as u8);
    }
    t.extend(std::iter::repeat_n(0, body_len));
    t
}

pub fn open(bytes: Vec<u8>) -> Result<Box<dyn AudioReader>, FormatError> {
    Mp3AudioFormat::new().create_reader(Box::new(Cursor::new(bytes)))
}

/// Reads `frames` frames from `start` as `f32`, one vector per channel.
pub fn read_f32(
    r: &mut dyn AudioReader,
    start: u64,
    frames: usize,
) -> Result<Vec<Vec<f32>>, FormatError> {
    let channels = r.spec().channel_count();
    let mut data = vec![0.0f32; channels * frames];
    {
        let block = AudioBlockMut::new(&mut data, channels, frames, frames).unwrap();
        r.read_samples(AnyBlockMut::F32(block), start)?;
    }
    Ok(data.chunks(frames.max(1)).map(<[f32]>::to_vec).collect())
}
