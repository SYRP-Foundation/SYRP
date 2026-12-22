// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.1-11 B1: the IIR designs against their analogue prototypes.

mod common;

use std::f64::consts::{PI, TAU};

use common::{SAMPLE_RATES, assert_filter_profile, audio_band};
use syrp_dsp_core::Complex;
use syrp_dsp_filters::{ArrayCoefficients, BUTTERWORTH_Q, FilterError, IirCoefficients};
use syrp_error::Diagnostic;

type C = Complex<f64>;
type Design = Result<IirCoefficients<f64>, FilterError>;

fn re(x: f64) -> C {
    C::new(x, 0.0)
}

/// Checks `design` at three sample rates and several corners against `prototype(s)`, with `s`
/// on the pre-warped frequency axis `j tan(ω/2) / tan(ω0/2)`.
fn check(name: &str, design: impl Fn(f64, f64) -> Design, prototype: impl Fn(C) -> C) {
    for fs in SAMPLE_RATES {
        for f0 in [30.0, 440.0, 5_000.0, 19_000.0] {
            let c = design(fs, f0).unwrap();
            for f in audio_band() {
                let s = C::new(0.0, (PI * f / fs).tan() / (PI * f0 / fs).tan());
                let actual = C::from_polar(
                    c.magnitude_for_frequency(f, fs),
                    c.phase_for_frequency(f, fs),
                );
                let what = format!("{name} fs={fs} f0={f0} f={f}");
                assert_filter_profile(actual, prototype(s), &what);
            }
        }
    }
}

#[test]
fn b1_first_order_designs_match_their_prototypes() {
    type I = IirCoefficients<f64>;
    check("low-pass", I::make_first_order_low_pass, |s| {
        re(1.0) / (s + 1.0)
    });
    check("high-pass", I::make_first_order_high_pass, |s| {
        s / (s + 1.0)
    });
    check("all-pass", I::make_first_order_all_pass, |s| {
        (re(1.0) - s) / (s + 1.0)
    });
}

#[test]
fn b1_second_order_designs_match_the_cookbook_prototypes() {
    type I = IirCoefficients<f64>;
    for q in [0.3, BUTTERWORTH_Q, 4.0] {
        let den = |s: C| s * s + s / q + 1.0;
        check(
            "low-pass",
            |fs, f| I::make_low_pass(fs, f, q),
            |s| re(1.0) / den(s),
        );
        check(
            "high-pass",
            |fs, f| I::make_high_pass(fs, f, q),
            |s| s * s / den(s),
        );
        check(
            "band-pass",
            |fs, f| I::make_band_pass(fs, f, q),
            |s| s / q / den(s),
        );
        check(
            "notch",
            |fs, f| I::make_notch(fs, f, q),
            |s| (s * s + 1.0) / den(s),
        );
        check(
            "all-pass",
            |fs, f| I::make_all_pass(fs, f, q),
            |s| (s * s - s / q + 1.0) / den(s),
        );
        for gain in [0.1, 1.0, 8.0] {
            let a = f64::sqrt(gain);
            let r = a.sqrt() / q;
            check(
                "low shelf",
                |fs, f| I::make_low_shelf(fs, f, q, gain),
                |s| (s * s + s * r + a) * a / (s * s * a + s * r + 1.0),
            );
            check(
                "high shelf",
                |fs, f| I::make_high_shelf(fs, f, q, gain),
                |s| (s * s * a + s * r + 1.0) * a / (s * s + s * r + a),
            );
            check(
                "peak",
                |fs, f| I::make_peak_filter(fs, f, q, gain),
                |s| (s * s + s * a / q + 1.0) / (s * s + s / (a * q) + 1.0),
            );
        }
    }
}

/// The published trigonometric form of the cookbook, for one design per numerator shape.
#[test]
fn b1_coefficients_equal_the_cookbook_formulas() {
    let (fs, f, q, gain) = (48_000.0, 3_000.0, 1.7, 3.0_f64);
    let (sin, cos) = (TAU * f / fs).sin_cos();
    let (alpha, a) = (sin / (2.0 * q), gain.sqrt());
    let peak = ArrayCoefficients::<f64>::make_peak_filter(fs, f, q, gain).unwrap();
    let low = ArrayCoefficients::<f64>::make_low_pass(fs, f, q).unwrap();
    let a0 = 1.0 + alpha / a;
    let m = -2.0 * cos;
    let expected_peak =
        [1.0 + alpha * a, m, 1.0 - alpha * a, a0, m, 1.0 - alpha / a].map(|c| c / a0);
    let half = (1.0 - cos) / 2.0;
    let expected_low =
        [half, 1.0 - cos, half, 1.0 + alpha, m, 1.0 - alpha].map(|c| c / (1.0 + alpha));
    for (actual, expected) in [(peak, expected_peak), (low, expected_low)] {
        for (x, y) in actual.iter().zip(expected) {
            assert!((x - y).abs() < 1e-14, "{actual:?} vs {expected:?}");
        }
    }
}

/// Choices the spec leaves open; the crate's `AGENTS.md` lists them for the parity harness.
#[test]
fn b1_design_conventions_syrp_choice() {
    let (fs, f) = (48_000.0, 1_000.0);
    // Band-pass: unit peak gain, not a peak of `q`.
    let band = IirCoefficients::<f64>::make_band_pass(fs, f, 5.0).unwrap();
    assert!((band.magnitude_for_frequency(f, fs) - 1.0).abs() < 1e-12);
    // Gain factors are linear.
    let shelf = IirCoefficients::<f64>::make_low_shelf(fs, f, 0.7, 4.0).unwrap();
    assert!((shelf.magnitude_for_frequency(0.0, fs) - 4.0).abs() < 1e-9);
    // Arrays are numerator first, scaled to a0 = 1.
    let raw = ArrayCoefficients::<f32>::make_first_order_high_pass(fs, f).unwrap();
    assert_eq!((raw[2], raw[0] + raw[1]), (1.0, 0.0));
}

#[test]
fn b1_array_forms_equal_the_single_calls_and_order_is_reported() {
    let c = IirCoefficients::<f32>::make_low_shelf(48_000.0, 200.0, 0.9, 0.5).unwrap();
    assert_eq!(c.order(), 2);
    let frequencies: Vec<f64> = audio_band().collect();
    let mut magnitudes = vec![0.0; frequencies.len()];
    let mut phases = magnitudes.clone();
    c.magnitudes_for_frequencies(&frequencies, &mut magnitudes, 48_000.0);
    c.phases_for_frequencies(&frequencies, &mut phases, 48_000.0);
    for ((&f, m), p) in frequencies.iter().zip(magnitudes).zip(phases) {
        assert_eq!(m, c.magnitude_for_frequency(f, 48_000.0));
        assert_eq!(p, c.phase_for_frequency(f, 48_000.0));
    }
}

#[test]
fn b1_invalid_designs_are_coded_errors() {
    type I = IirCoefficients<f32>;
    let code = |r: Result<I, FilterError>| {
        let error = r.unwrap_err();
        assert!(!error.to_string().is_empty());
        error.code().as_str().to_owned()
    };
    for f in [0.0, -1.0, 24_000.0, f64::NAN, f64::INFINITY] {
        assert_eq!(
            code(I::make_first_order_low_pass(48_000.0, f)),
            "SYRP-DSP-0005"
        );
        assert_eq!(code(I::make_notch(48_000.0, f, 1.0)), "SYRP-DSP-0005");
    }
    for fs in [0.0, -48_000.0, f64::NAN, f64::INFINITY] {
        assert_eq!(code(I::make_low_pass(fs, 10.0, 1.0)), "SYRP-DSP-0005");
    }
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(code(I::make_low_pass(48_000.0, 10.0, bad)), "SYRP-DSP-0006");
        let shelf = I::make_high_shelf(48_000.0, 10.0, 1.0, bad);
        assert_eq!(code(shelf), "SYRP-DSP-0006");
    }
    let long = [1.0_f32; I::MAX_ORDER + 2];
    for (b, a) in [
        (&[][..], &[1.0][..]),
        (&[1.0], &[]),
        (&[1.0], &[0.0]),
        (&[f32::NAN], &[1.0]),
        (&[f32::MAX], &[f32::MIN_POSITIVE]),
        (&[1.0], &[f32::INFINITY]),
        (&long, &[1.0]),
        (&[1.0], &long),
    ] {
        assert_eq!(code(I::new(b, a)), "SYRP-DSP-0007");
    }
    assert_eq!(I::new(&long[1..], &[1.0]).unwrap().order(), I::MAX_ORDER);
    // Split with `.lines()`: Windows CI checks out with CRLF.
    let catalogue = include_str!("../../../../errors/dsp.toml");
    for code in ["SYRP-DSP-0005", "SYRP-DSP-0006", "SYRP-DSP-0007"] {
        let line = format!("code = \"{code}\"");
        assert!(catalogue.lines().any(|l| l.trim() == line));
    }
}
