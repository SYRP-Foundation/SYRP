// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Helpers shared by the integration tests.
#![allow(dead_code, reason = "each test binary uses a subset")]

use std::f64::consts::{PI, TAU};

use syrp_audio_api::{AudioBlockMut, ProcessConfig};
use syrp_dsp_core::{Complex, DspProcessor, DspSample, DspSpec, ProcessContext};

/// The three sample rates of the `filter` profile (master plan §9.3).
pub const SAMPLE_RATES: [f64; 3] = [44_100.0, 48_000.0, 96_000.0];

/// 61 frequencies from 20 Hz to 20 kHz, evenly spaced in pitch.
pub fn audio_band() -> impl Iterator<Item = f64> {
    (0..=60).map(|i| 20.0 * 1000.0_f64.powf(f64::from(i) / 60.0))
}

pub fn spec(sample_rate: f64, channels: usize) -> DspSpec {
    let config = ProcessConfig::new(sample_rate, 512).expect("valid config");
    DspSpec::new(config, channels)
}

/// The `filter` profile: magnitude within ±0.01 dB and phase within ±0.1°. Where the expected
/// gain is below -120 dB only the magnitude is checked, against that floor.
#[track_caller]
pub fn assert_filter_profile(actual: Complex<f64>, expected: Complex<f64>, what: &str) {
    if expected.norm() < 1e-6 {
        assert!(actual.norm() < 2e-6, "{what}: {actual} should be silent");
        return;
    }
    let ratio = actual / expected;
    let (db, degrees) = (20.0 * ratio.norm().log10(), ratio.arg() * 180.0 / PI);
    assert!(db.abs() <= 0.01, "{what}: {db} dB off");
    assert!(degrees.abs() <= 0.1, "{what}: {degrees} degrees off");
}

/// `Σ h[n] e^(-jωn)`: the response of an impulse response.
pub fn dtft(h: &[f64], frequency: f64, sample_rate: f64) -> Complex<f64> {
    let w = TAU * frequency / sample_rate;
    let term = |(n, &x): (usize, &f64)| Complex::from_polar(x, -w * n as f64);
    h.iter().enumerate().map(term).sum()
}

/// Runs `p` in place over `channels` planar channels held in `data`, in blocks of `block`.
pub fn run<S: DspSample>(
    p: &mut impl DspProcessor<S>,
    data: &mut [S::Element],
    channels: usize,
    block: usize,
) {
    let frames = data.len() / channels;
    let mut whole = AudioBlockMut::new(data, channels, frames, frames).expect("valid block");
    let mut start = 0;
    while start < frames {
        let end = (start + block).min(frames);
        p.process(&mut ProcessContext::replacing(
            whole.slice_frames_mut(start..end),
        ));
        start = end;
    }
}
