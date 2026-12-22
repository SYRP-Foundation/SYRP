// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Shared helpers for the integration tests: streams written by the B4 writer.
#![allow(dead_code)]

use std::io::{Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex};

use syrp_audio_api::{AudioBlock, AudioBlockMut, ChannelSet};
use syrp_format_api::{
    AudioFormat, AudioReader, AudioSpec, FormatError, Metadata, SampleKind, WriterOptions,
};
use syrp_format_ogg::OggVorbisAudioFormat;

/// A sink the test can look into after the writer is done with it.
#[derive(Clone, Default)]
pub struct Shared(Arc<Mutex<Vec<u8>>>);

impl Shared {
    pub fn bytes(&self) -> Vec<u8> {
        self.0.lock().unwrap().clone()
    }
}

impl Write for Shared {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Seek for Shared {
    fn seek(&mut self, _: SeekFrom) -> std::io::Result<u64> {
        Ok(0)
    }
}

/// The 1 kHz sine of the quality table, amplitude 0.5 (mono, `frames` long).
pub fn sine(rate: f64, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|i| 0.5 * (std::f64::consts::TAU * 1000.0 * i as f64 / rate).sin() as f32)
        .collect()
}

/// A burst of white noise (xorshift, amplitude 0.5) after `lead` frames of silence.
pub fn noise_burst(frames: usize, lead: usize) -> Vec<f32> {
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    (0..frames)
        .map(|i| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            if i < lead {
                0.0
            } else {
                ((x >> 11) as f64 / (1u64 << 53) as f64 - 0.5) as f32
            }
        })
        .collect()
}

pub fn spec(rate: f64, channels: ChannelSet) -> AudioSpec {
    AudioSpec::new(rate, channels, 32, SampleKind::Float).unwrap()
}

/// Writes planar `data` in blocks of 1,000 frames at `quality` (`None` for the default).
pub fn write_ogg(
    rate: f64,
    data: &[Vec<f32>],
    quality: Option<u32>,
    meta: Metadata,
) -> Result<Vec<u8>, FormatError> {
    let mut options = WriterOptions::new(spec(rate, ChannelSet::canonical(data.len() as u32)))
        .with_metadata(meta);
    if let Some(q) = quality {
        options = options.with_quality(q);
    }
    let out = Shared::default();
    let mut w = OggVorbisAudioFormat::new().create_writer(Box::new(out.clone()), &options)?;
    for from in (0..data[0].len()).step_by(1000) {
        let n = 1000.min(data[0].len() - from);
        let flat: Vec<f32> = data
            .iter()
            .flat_map(|c| c[from..from + n].iter().copied())
            .collect();
        w.write(AudioBlock::new(&flat, data.len(), n, n).unwrap().into())?;
    }
    w.finish()?;
    Ok(out.bytes())
}

pub fn open(bytes: Vec<u8>) -> Result<Box<dyn AudioReader>, FormatError> {
    OggVorbisAudioFormat::new().create_reader(Box::new(std::io::Cursor::new(bytes)))
}

/// `frames` frames from `start`, channel after channel (zeros outside the file).
pub fn read(r: &mut dyn AudioReader, start: i64, frames: usize) -> Result<Vec<f32>, FormatError> {
    let ch = r.spec().channel_count();
    let mut buf = vec![0.0f32; ch * frames];
    r.read(
        AudioBlockMut::new(&mut buf, ch, frames, frames)
            .unwrap()
            .into(),
        start,
    )?;
    Ok(buf)
}

/// Signal-to-noise ratio in dB of `got` against `want`.
pub fn snr_db(want: &[f32], got: &[f32]) -> f64 {
    let signal: f64 = want.iter().map(|&v| f64::from(v).powi(2)).sum();
    let noise: f64 = want
        .iter()
        .zip(got)
        .map(|(&a, &b)| (f64::from(a) - f64::from(b)).powi(2))
        .sum();
    10.0 * (signal / noise.max(1e-30)).log10()
}
