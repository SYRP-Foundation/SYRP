// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.1-11 B6 (delay line) and B7 for it.

mod common;

use std::f64::consts::TAU;

use common::{
    SAMPLE_RATES, assert_filter_profile, assert_packs_match, audio_band, dtft, noise, run, spec,
};
use proptest::prelude::*;
use syrp_dsp_core::{Complex, DspProcessor};
use syrp_dsp_filters::DelayLine;
use syrp_dsp_filters::interpolation::{self, Interpolation, Lagrange3rd, Linear, Thiran};
use syrp_error::Diagnostic;
use syrp_rt::no_alloc;
use syrp_simd::{F32x4, F32x8, F64x4};

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

fn line<I: Interpolation>(max: usize, delay: f32) -> DelayLine<f64, I> {
    let mut line = DelayLine::new(max);
    line.set_delay(delay);
    line.prepare(&spec(48_000.0, 1)).unwrap();
    line
}

fn check_whole_delays<I: Interpolation>() {
    let input = noise::<f64>(1, 400);
    for max in [0_usize, 1, 2, 37, 128] {
        for delay in [0, 1, 2, 3, max / 2, max] {
            let delay = delay.min(max);
            let mut y = input.clone();
            run(&mut line::<I>(max, delay as f32), &mut y, 1, 50);
            assert!(y[..delay].iter().all(|&y| y == 0.0));
            assert_eq!(y[delay..], input[..400 - delay], "delay {delay} of {max}");
        }
    }
}

#[test]
fn b6_whole_delays_are_exact_with_every_interpolation() {
    check_whole_delays::<interpolation::None>();
    check_whole_delays::<Linear>();
    check_whole_delays::<Lagrange3rd>();
    check_whole_delays::<Thiran>();
}

/// Checks the measured response for `delay` against `expected(z⁻¹)`, and its delay near DC.
fn check_response<I: Interpolation>(delay: f32, expected: impl Fn(Complex<f64>) -> Complex<f64>) {
    let mut h = vec![0.0; 16_384];
    h[0] = 1.0;
    run(&mut line::<I>(20, delay), &mut h, 1, 512);
    for fs in SAMPLE_RATES {
        for f in audio_band() {
            let z = Complex::from_polar(1.0, -TAU * f / fs);
            let what = format!("delay {delay}, {f} Hz at {fs}");
            assert_filter_profile(dtft(&h, f, fs), expected(z), &what);
        }
    }
    let measured = -dtft(&h, 1.0, 48_000.0).arg() / (TAU / 48_000.0);
    assert!(
        (measured - f64::from(delay)).abs() < 1e-6,
        "{delay}: {measured}"
    );
}

#[test]
fn b6_fractional_delays_match_the_analytic_responses() {
    for delay in [0.25_f32, 0.5, 0.75, 1.125, 7.5, 13.875, 19.625] {
        let d = f64::from(delay);
        let (i, f) = (d.floor() as i32, d.fract());
        check_response::<Linear>(delay, |z| z.powi(i) * (1.0 - f + z * f));
        let first = (i - 1).max(0);
        let t = d - f64::from(first);
        check_response::<Lagrange3rd>(delay, |z| {
            z.powi(first)
                * (-(t - 1.0) * (t - 2.0) * (t - 3.0) / 6.0 + z * (t * (t - 2.0) * (t - 3.0) / 2.0)
                    - z.powi(2) * (t * (t - 1.0) * (t - 3.0) / 2.0)
                    + z.powi(3) * (t * (t - 1.0) * (t - 2.0) / 6.0))
        });
        // Between golden-ratio bounds from 0.618 samples up; see `Thiran`.
        let whole = (d - 0.618).floor().max(0.0);
        let t = d - whole;
        let a = (1.0 - t) / (1.0 + t);
        check_response::<Thiran>(delay, |z| z.powi(whole as i32) * (z + a) / (z * a + 1.0));
    }
}

#[test]
fn b6_syrp_choices_rounding_clamping_and_latency() {
    // `None` takes the nearest sample.
    for (delay, whole) in [(2.49, 2), (2.5, 3), (2.9, 3)] {
        let mut y = [1.0, 0.0, 0.0, 0.0];
        run(&mut line::<interpolation::None>(3, delay), &mut y, 1, 4);
        assert_eq!(y.iter().position(|&y| y == 1.0), Some(whole));
    }
    let mut l = DelayLine::<f32>::new(10);
    for (set, get) in [
        (-1.0, 0.0),
        (99.0, 10.0),
        (f32::NAN, 0.0),
        (f32::INFINITY, 10.0),
    ] {
        l.set_delay(set);
        assert_eq!(l.delay(), get);
    }
    // Under a thousandth of a sample, Thiran passes the input through.
    let mut y = [1.0, 0.5, 0.25];
    run(&mut line::<Thiran>(3, 0.000_5), &mut y, 1, 3);
    assert_eq!(y, [1.0, 0.5, 0.25]);
}

#[test]
fn b6_thiran_is_stable_and_flat_across_its_range() {
    for step in 1..=400_u16 {
        let delay = 0.01 * f32::from(step);
        let mut h = vec![0.0; 8_192];
        h[0] = 1.0;
        run(&mut line::<Thiran>(4, delay), &mut h, 1, 512);
        // An all-pass keeps the energy, and a stable one lets it all out.
        let energy: f64 = h.iter().map(|h| h * h).sum();
        assert!((energy - 1.0).abs() < 1e-9, "delay {delay}: {energy}");
        assert!(
            h[8_000..].iter().all(|h| h.abs() < 1e-12),
            "delay {delay} rings"
        );
    }
}

#[test]
fn b6_taps_do_not_disturb_the_line() {
    let input = noise::<f64>(2, 300);
    let mut plain = line::<Lagrange3rd>(50, 20.25);
    let mut tapped = line::<Lagrange3rd>(50, 20.25);
    for (n, &x) in input.iter().enumerate() {
        plain.push_sample(0, x);
        tapped.push_sample(0, x);
        let tap = tapped.pop_sample(0, Some(50.0), false);
        assert_eq!(tap, if n < 50 { 0.0 } else { input[n - 50] });
        let expected = plain.pop_sample(0, None, true);
        assert_eq!(tapped.pop_sample(0, Some(20.25), true), expected);
        assert_eq!(tapped.delay(), 20.25);
    }
}

#[test]
fn b6_changing_the_maximum_clears_the_line() {
    let mut l = line::<Linear>(8, 8.0);
    l.push_sample(0, 1.0);
    l.set_maximum_delay_in_samples(4).unwrap();
    assert_eq!((l.maximum_delay_in_samples(), l.delay()), (4, 4.0));
    let mut y = vec![0.0; 32];
    run(&mut l, &mut y, 1, 32);
    assert!(y.iter().all(|&y| y == 0.0));
    let error = l.set_maximum_delay_in_samples(usize::MAX).unwrap_err();
    assert_eq!(error.code().as_str(), "SYRP-DSP-0001");
    assert_eq!(l.maximum_delay_in_samples(), 4);
    l.push_sample(0, 1.0);
    l.reset();
    run(&mut l, &mut y, 1, 32);
    assert!(y.iter().all(|&y| y == 0.0));
}

proptest! {
    #[test]
    fn b6_modulated_delays_stay_bounded(seed in any::<u64>()) {
        let v = noise::<f32>(seed, 2 * 3_000);
        let mut lagrange = DelayLine::<f32, Lagrange3rd>::new(30);
        let mut thiran = DelayLine::<f32, Thiran>::new(30);
        lagrange.prepare(&spec(48_000.0, 1)).unwrap();
        thiran.prepare(&spec(48_000.0, 1)).unwrap();
        for v in v.chunks(2) {
            let delay = Some(15.0 + 15.0 * v[1]);
            lagrange.push_sample(0, v[0]);
            thiran.push_sample(0, v[0]);
            let (a, b) = (lagrange.pop_sample(0, delay, true), thiran.pop_sample(0, delay, true));
            prop_assert!(a.abs() < 4.0 && b.abs() < 1e3, "{} {}", a, b);
        }
    }

    #[test]
    fn b7_delay_line_lane_packs_equal_scalar(
        delay in 0.0..40.0_f32, seed in any::<u64>(), block in 1..200_usize,
    ) {
        let mut a = DelayLine::<f32, Thiran>::new(40);
        let mut b = DelayLine::<F32x8, Thiran>::new(40);
        a.set_delay(delay);
        b.set_delay(delay);
        assert_packs_match(a, b, seed, block);
        let mut a = DelayLine::<f32, Lagrange3rd>::new(40);
        let mut b = DelayLine::<F32x4, Lagrange3rd>::new(40);
        a.set_delay(delay);
        b.set_delay(delay);
        assert_packs_match(a, b, seed, block);
        let mut a = DelayLine::<f64>::new(40);
        let mut b = DelayLine::<F64x4>::new(40);
        a.set_delay(delay);
        b.set_delay(delay);
        assert_packs_match(a, b, seed, block);
    }
}

#[test]
fn b7_delay_line_audio_calls_are_allocation_free() {
    let mut l = DelayLine::<F32x8, Thiran>::new(100);
    l.prepare(&spec(48_000.0, 11)).unwrap();
    let mut data = noise::<f32>(4, 11 * 128);
    no_alloc(|| {
        run(&mut l, &mut data, 11, 50);
        l.set_delay(20.3);
        l.push_sample(1, F32x8::from_array([0.1; 8]));
        l.pop_sample(1, Some(3.3), false);
        l.pop_sample(1, None, true);
        l.reset();
    });
    assert!(data.iter().all(|x| x.is_finite()));
}
