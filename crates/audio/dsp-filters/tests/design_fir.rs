// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.1-11 B3: every FIR design meets its specification.

mod common;

use common::{db, ripples, worst};
use syrp_dsp_core::WindowingMethod;
use syrp_dsp_filters::{FilterDesign, FilterError, FirCoefficients};
use syrp_error::Diagnostic;

type D = FilterDesign<f64>;
const FS: f64 = 48_000.0;

fn fir_ripples(c: &FirCoefficients<f64>, pass: f64, stop: f64) -> (f64, f64) {
    assert_eq!(
        c.group_delay_samples(),
        Some(c.order() as f64 / 2.0),
        "linear phase"
    );
    ripples(|f| c.magnitude_for_frequency(f, FS), pass, stop, FS)
}

#[test]
fn b3_window_method_meets_each_windows_attenuation() {
    use WindowingMethod as W;
    // Textbook stopband attenuation (dB) and transition width (in units of 1 / order).
    for (window, attenuation, width) in [
        (W::Rectangular, 20.0, 2.0),
        (W::Triangular, 24.0, 4.0),
        (W::Hann, 43.0, 4.0),
        (W::Hamming, 50.0, 4.0),
        (W::Blackman, 73.0, 6.0),
        (W::BlackmanHarris, 105.0, 8.0),
        (W::FlatTop, 80.0, 11.0),
        (W::Kaiser, 78.0, 6.0),
    ] {
        for order in [120, 121] {
            let c = D::design_fir_lowpass_window_method(8_000.0, FS, order, window, 8.0).unwrap();
            assert_eq!(c.order(), order);
            let half = 0.5 * width * FS / order as f64;
            let (pass, stop) = fir_ripples(&c, 8_000.0 - half, 8_000.0 + half);
            let limit = 10.0_f64.powf(-attenuation / 20.0);
            assert!(stop <= limit, "{window:?}/{order}: {} dB", db(stop));
            assert!(pass <= limit * 1.3, "{window:?}/{order}: passband {pass}");
        }
    }
}

#[test]
fn b3_kaiser_method_meets_the_specification() {
    for (width, amplitude) in [
        (0.1, -15.0),
        (0.05, -30.0),
        (0.05, -60.0),
        (0.01, -80.0),
        (0.02, -120.0),
    ] {
        let c = D::design_fir_lowpass_kaiser_method(9_000.0, FS, width, amplitude).unwrap();
        let half = 0.5 * width * FS;
        let (pass, stop) = fir_ripples(&c, 9_000.0 - half, 9_000.0 + half);
        // Kaiser's formulas are fits: allow one decibel, as the documentation says.
        let limit = 10.0_f64.powf((amplitude + 1.0) / 20.0);
        assert!(
            pass.max(stop) <= limit,
            "{width} {amplitude}: {pass} {stop}"
        );
    }
}

#[test]
fn b3_transition_method_follows_the_spline() {
    for spline in [1.0, 2.0, 3.0] {
        for order in [400, 401] {
            let c =
                D::design_fir_lowpass_transition_method(8_000.0, FS, order, 0.1, spline).unwrap();
            let gain = |f| c.magnitude_for_frequency(f, FS);
            let (pass, stop) = fir_ripples(&c, 5_400.0, 10_600.0);
            assert!(pass.max(stop) < 2.5e-3, "{spline}: {pass} {stop}");
            assert!((gain(8_000.0) - 0.5).abs() < 2e-3);
            if spline == 1.0 {
                // A first-order spline is a straight line from edge to edge.
                assert!((gain(6_800.0) - 0.75).abs() < 5e-3);
                assert!((gain(9_200.0) - 0.25).abs() < 5e-3);
            }
        }
    }
}

/// The squared error the least-squares method minimises, by summation.
fn squared_error(c: &FirCoefficients<f64>, pass: f64, stop: f64, weight: f64) -> f64 {
    let n = 4_000;
    let middle = c.order() as f64 / 2.0;
    let amplitude = |f: f64| -> f64 {
        let w = std::f64::consts::TAU * f / FS;
        let term = |(i, h): (usize, &f64)| h * (w * (i as f64 - middle)).cos();
        c.taps().iter().enumerate().map(term).sum()
    };
    let mean = |from: f64, to: f64, target: f64| -> f64 {
        let step = (to - from) / f64::from(n);
        (0..n)
            .map(|i| (amplitude(from + step * (f64::from(i) + 0.5)) - target).powi(2) * step)
            .sum()
    };
    mean(0.0, pass, 1.0) + weight * mean(stop, FS / 2.0, 0.0)
}

#[test]
fn b3_least_squares_method_minimises_the_weighted_error() {
    let (pass, stop) = (6_800.0, 9_200.0);
    for order in [40, 41] {
        for weight in [1.0, 100.0] {
            let c = D::design_fir_lowpass_least_squares_method(8_000.0, FS, order, 0.05, weight)
                .unwrap();
            let (p, s) = fir_ripples(&c, pass, stop);
            assert!(p < 0.1 && s < 0.03, "{order} {weight}: {p} {s}");
            let least = squared_error(&c, pass, stop, weight);
            // Any symmetric change makes it worse.
            for i in 0..=order / 2 {
                for change in [-1e-3, 1e-3] {
                    let mut taps = c.taps().to_vec();
                    taps[i] += change;
                    taps[order - i] = taps[i];
                    let other = FirCoefficients::new(&taps).unwrap();
                    assert!(squared_error(&other, pass, stop, weight) > least);
                }
            }
        }
    }
    // More weight on the stopband lowers it.
    let stopband = |weight| {
        let c = D::design_fir_lowpass_least_squares_method(8_000.0, FS, 40, 0.05, weight).unwrap();
        fir_ripples(&c, pass, stop).1
    };
    assert!(stopband(100.0) < 0.5 * stopband(1.0));
    // Long filters, whose equations are nearly singular, stay well behaved in the transition.
    let c = D::design_fir_lowpass_least_squares_method(8_000.0, FS, 300, 0.1, 1.0).unwrap();
    let (p, s) = fir_ripples(&c, 5_600.0, 10_400.0);
    assert!(p.max(s) < 1e-5, "{p} {s}");
    assert!(worst(|f| c.magnitude_for_frequency(f, FS), 0.0, 24_000.0, |g| g) < 1.2);
}

#[test]
fn b3_half_band_equiripple_method_meets_the_specification_with_the_fewest_taps() {
    for (width, amplitude) in [
        (0.3, -20.0),
        (0.1, -40.0),
        (0.05, -60.0),
        (0.02, -90.0),
        (0.1, -140.0),
        (0.004, -100.0),
    ] {
        let c = D::design_fir_lowpass_half_band_equiripple_method(width, amplitude).unwrap();
        let middle = c.order() / 2;
        assert_eq!(c.order() % 4, 2);
        assert_eq!(c.taps()[middle], 0.5);
        assert!((1..=middle / 2).all(|k| c.taps()[middle - 2 * k] == 0.0));
        let half = 0.5 * width * FS;
        let (pass, stop) = fir_ripples(&c, 12_000.0 - half, 12_000.0 + half);
        let limit = 10.0_f64.powf(amplitude / 20.0);
        let worst = pass.max(stop);
        assert!(
            worst <= limit * 1.001,
            "{width} {amplitude}: {} dB",
            db(worst)
        );
        assert!(
            (pass / stop - 1.0).abs() < 0.02,
            "equal ripples: {pass} {stop}"
        );
        // An equiripple design needs about (A - 8) / (2.285 Δω) * 0.9 taps or fewer; Kaiser's
        // method is the longer reference.
        let kaiser = D::design_fir_lowpass_kaiser_method(12_000.0, FS, width, amplitude).unwrap();
        assert!(
            c.order() <= kaiser.order() + 4,
            "{} vs {}",
            c.order(),
            kaiser.order()
        );
    }
}

/// Details the spec leaves open; the crate's `AGENTS.md` lists them for the parity harness.
#[test]
fn b3_fir_conventions_syrp_choice() {
    use WindowingMethod::Rectangular;
    // The window method does not rescale the taps to unit DC gain.
    let c = D::design_fir_lowpass_window_method(12_000.0, FS, 2, Rectangular, 0.0).unwrap();
    let side = 1.0 / std::f64::consts::PI;
    for (tap, expected) in c.taps().iter().zip([side, 0.5, side]) {
        assert!((tap - expected).abs() < 1e-15);
    }
}

#[test]
fn b3_unusable_fir_specifications_are_coded_errors() {
    use WindowingMethod::Hann;
    fn code<T: std::fmt::Debug>(r: Result<T, FilterError>) -> String {
        r.unwrap_err().code().as_str().to_owned()
    }
    let window = |f, order| D::design_fir_lowpass_window_method(f, FS, order, Hann, 0.0);
    assert_eq!(code(window(24_000.0, 10)), "SYRP-DSP-0005");
    assert_eq!(code(window(1_000.0, 0)), "SYRP-DSP-0006");
    assert_eq!(code(window(1_000.0, usize::MAX)), "SYRP-DSP-0006");
    let kaiser = |f, width, db| D::design_fir_lowpass_kaiser_method(f, FS, width, db);
    assert_eq!(
        code(kaiser(500.0, 0.1, -60.0)),
        "SYRP-DSP-0005",
        "edge below 0 Hz"
    );
    assert_eq!(code(kaiser(12_000.0, 0.5, -60.0)), "SYRP-DSP-0006");
    assert_eq!(code(kaiser(12_000.0, f64::NAN, -60.0)), "SYRP-DSP-0006");
    assert_eq!(
        code(kaiser(12_000.0, 1e-7, -60.0)),
        "SYRP-DSP-0006",
        "too long"
    );
    for db in [0.0, 6.0, f64::NAN, f64::NEG_INFINITY] {
        assert_eq!(code(kaiser(12_000.0, 0.1, db)), "SYRP-DSP-0006");
    }
    let spline = D::design_fir_lowpass_transition_method(9_000.0, FS, 9, 0.1, 0.0);
    assert_eq!(code(spline), "SYRP-DSP-0006");
    let squares =
        |order, weight| D::design_fir_lowpass_least_squares_method(9_000.0, FS, order, 0.1, weight);
    assert_eq!(code(squares(10, -1.0)), "SYRP-DSP-0006");
    assert_eq!(code(squares(2_049, 1.0)), "SYRP-DSP-0006");
    let equiripple = D::design_fir_lowpass_half_band_equiripple_method(1e-4, -100.0);
    assert_eq!(code(equiripple), "SYRP-DSP-0006");
}
