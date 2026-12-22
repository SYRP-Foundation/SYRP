// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Helpers shared by the integration tests.
#![allow(dead_code, reason = "each test binary uses a subset")]

use std::f64::consts::{PI, TAU};

use syrp_audio_api::{AudioBlockMut, ProcessConfig};
use syrp_dsp_core::{Complex, DspFloat, DspProcessor, DspSample, DspSpec, ProcessContext};
use syrp_testkit::NoiseRng;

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

/// `len` samples of white noise in `-1..1`.
pub fn noise<T: DspFloat>(seed: u64, len: usize) -> Vec<T> {
    let mut rng = NoiseRng::new(seed);
    (0..len)
        .map(|_| T::from_f64(rng.next_bipolar(1.0).into()))
        .collect()
}

/// B7: `make::<S>()` run over `S::LANES` channels in blocks of `block` must give, bit for bit,
/// what one scalar filter per channel gives.
#[track_caller]
pub fn assert_lanes_match<S, P, Q>(
    make: impl Fn() -> P,
    make_scalar: impl Fn() -> Q,
    seed: u64,
    block: usize,
) where
    S: DspSample<Element: DspFloat>,
    P: DspProcessor<S>,
    Q: DspProcessor<S::Element>,
    S::Element: DspSample<Element = S::Element>,
{
    let frames = 300;
    let mut packed: Vec<S::Element> = noise(seed, S::LANES * frames);
    let mut scalar = packed.clone();
    run::<S>(&mut make(), &mut packed, S::LANES, block);
    for channel in scalar.chunks_mut(frames) {
        run::<S::Element>(&mut make_scalar(), channel, 1, block);
    }
    assert!(packed == scalar, "lanes differ from scalar");
}

/// A linear gain in decibels.
pub fn db(gain: f64) -> f64 {
    20.0 * gain.log10()
}

/// The largest `f(gain)` over `n` frequencies from `from` to `to`, ends included.
pub fn worst(gain: impl Fn(f64) -> f64, from: f64, to: f64, f: impl Fn(f64) -> f64) -> f64 {
    let n = 3_000;
    (0..=n)
        .map(|i| f(gain(from + (to - from) * f64::from(i) / f64::from(n))))
        .fold(0.0, f64::max)
}

/// The largest deviation from 1 up to `pass` and the largest gain from `stop` on.
pub fn ripples(gain: impl Fn(f64) -> f64, pass: f64, stop: f64, sample_rate: f64) -> (f64, f64) {
    (
        worst(&gain, 0.0, pass, |g| (g - 1.0).abs()),
        worst(&gain, stop, sample_rate / 2.0, |g| g),
    )
}

/// B7: `packed`, filtering eleven channels (at least one full pack and a partial one), must
/// give, bit for bit, what `scalar` gives.
#[track_caller]
pub fn assert_packs_match<S>(
    mut scalar: impl DspProcessor<S::Element>,
    mut packed: impl DspProcessor<S>,
    seed: u64,
    block: usize,
) where
    S: DspSample<Element: DspFloat>,
    S::Element: DspSample<Element = S::Element>,
{
    let mut expected: Vec<S::Element> = noise(seed, 11 * 300);
    let mut actual = expected.clone();
    scalar.prepare(&spec(48_000.0, 11)).unwrap();
    packed.prepare(&spec(48_000.0, 11)).unwrap();
    run(&mut scalar, &mut expected, 11, block);
    run(&mut packed, &mut actual, 11, block);
    assert!(actual == expected, "lanes differ from scalar");
}
