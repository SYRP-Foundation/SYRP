// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Test signals, files the operating system encodes, and reading helpers.
#![allow(dead_code, reason = "each test binary uses part of this")]

use syrp_audio_api::{AudioBlock, AudioBlockMut, ChannelSet};
use syrp_format_api::{AudioFormat, AudioReader, AudioSpec, SampleKind, WriterOptions};

#[cfg(target_os = "macos")]
pub mod apple;
#[cfg(windows)]
pub mod windows;

pub const RATE: f64 = 48_000.0;

/// A deterministic tone per channel, amplitude 0.5, one `Vec` per channel.
pub fn tone(channels: usize, frames: usize) -> Vec<Vec<f32>> {
    let channel = |ch: usize| {
        let step = std::f64::consts::TAU * (440.0 + 110.0 * ch as f64) / RATE;
        (0..frames).map(move |i| (0.5 * (step * i as f64).sin()) as f32)
    };
    (0..channels).map(|ch| channel(ch).collect()).collect()
}

/// `tone` rounded to multiples of 2^-15, so 16-bit files hold it exactly.
pub fn tone16(channels: usize, frames: usize) -> Vec<Vec<f32>> {
    let mut t = tone(channels, frames);
    for v in t.iter_mut().flatten() {
        *v = (*v * 32768.0).round() / 32768.0;
    }
    t
}

/// A 16-bit WAV written by Syrp's own codec.
pub fn wav16(audio: &[Vec<f32>]) -> Vec<u8> {
    let set = ChannelSet::canonical(audio.len() as u32);
    let spec = AudioSpec::new(RATE, set, 16, SampleKind::Int).unwrap();
    let out = Shared::default();
    let format = syrp_format_wav::WavAudioFormat::new();
    let mut w = format
        .create_writer(Box::new(out.clone()), &WriterOptions::new(spec))
        .unwrap();
    let (n, flat) = (audio[0].len(), audio.concat());
    w.write(AudioBlock::new(&flat, audio.len(), n, n).unwrap().into())
        .unwrap();
    w.finish().unwrap();
    out.0.lock().unwrap().get_ref().clone()
}

#[derive(Clone, Default)]
struct Shared(std::sync::Arc<std::sync::Mutex<std::io::Cursor<Vec<u8>>>>);

impl std::io::Write for Shared {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl std::io::Seek for Shared {
    fn seek(&mut self, p: std::io::SeekFrom) -> std::io::Result<u64> {
        self.0.lock().unwrap().seek(p)
    }
}

/// Reads `frames` frames from `start`, one `Vec` per channel.
pub fn read_at(r: &mut dyn AudioReader, start: u64, frames: usize) -> Vec<Vec<f32>> {
    let channels = r.spec().channel_count();
    let mut flat = vec![f32::NAN; channels * frames];
    let block = AudioBlockMut::new(&mut flat, channels, frames, frames).unwrap();
    r.read_samples(block.into(), start).unwrap();
    flat.chunks(frames).map(<[f32]>::to_vec).collect()
}

/// Signal-to-noise ratio of `got` against `want`, in dB, over all channels.
pub fn snr(want: &[Vec<f32>], got: &[Vec<f32>]) -> f64 {
    let (mut signal, mut noise) = (0.0, 0.0);
    for (w, g) in want.iter().flatten().zip(got.iter().flatten()) {
        signal += f64::from(*w).powi(2);
        noise += (f64::from(*w) - f64::from(*g)).powi(2);
    }
    10.0 * (signal / noise).log10()
}
