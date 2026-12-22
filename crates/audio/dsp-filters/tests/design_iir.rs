// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.1-11 B3: every IIR design meets its specification.

mod common;

use common::{db, ripples, worst};
use syrp_dsp_filters::{FilterDesign, FilterError, IirCoefficients};
use syrp_error::Diagnostic;

type D = FilterDesign<f64>;
const FS: f64 = 48_000.0;

fn cascade_gain(sections: &[IirCoefficients<f64>]) -> impl Fn(f64) -> f64 + '_ {
    |f| {
        sections
            .iter()
            .map(|s| s.magnitude_for_frequency(f, FS))
            .product()
    }
}

/// Second-order sections are stable when `|a2| < 1` and `|a1| < 1 + a2`.
fn assert_stable(sections: &[IirCoefficients<f64>]) {
    for s in sections {
        let a = s.denominator();
        let a2 = a.get(2).copied().unwrap_or(0.0);
        assert!(a2.abs() < 1.0 && a[1].abs() < 1.0 + a2, "{s:?}");
    }
}

#[test]
fn b3_butterworth_of_a_given_order_matches_its_formula() {
    for order in 1..=12 {
        for f0 in [100.0, 1_000.0, 20_000.0] {
            let s = D::design_iir_lowpass_high_order_butterworth_method(f0, FS, order).unwrap();
            assert_eq!(s.iter().map(IirCoefficients::order).sum::<usize>(), order);
            assert_stable(&s);
            let high = D::design_iir_highpass_high_order_butterworth_method(f0, FS, order).unwrap();
            assert_stable(&high);
            let (gain, high) = (cascade_gain(&s), cascade_gain(&high));
            let warp = |f: f64| (std::f64::consts::PI * f / FS).tan();
            for i in 1..40 {
                let f = 600.0 * f64::from(i);
                let x = (warp(f) / warp(f0)).powi(2 * order as i32);
                let expected = (1.0 / (1.0 + x)).sqrt();
                if expected > 1e-6 {
                    assert!((gain(f) / expected - 1.0).abs() < 1e-6, "{order} {f0} {f}");
                }
                let expected = (x / (1.0 + x)).sqrt();
                if expected > 1e-6 {
                    assert!(
                        (high(f) / expected - 1.0).abs() < 1e-6,
                        "high {order} {f0} {f}"
                    );
                }
            }
        }
    }
}

type BandDesign = fn(f64, f64, f64, f64, f64) -> Result<Vec<IirCoefficients<f64>>, FilterError>;

#[test]
fn b3_iir_methods_meet_the_specification_with_the_lowest_order() {
    let designs: [(&str, BandDesign); 4] = [
        (
            "Butterworth",
            D::design_iir_lowpass_high_order_butterworth_method_for_bands,
        ),
        (
            "Chebyshev I",
            D::design_iir_lowpass_high_order_chebyshev1_method,
        ),
        (
            "Chebyshev II",
            D::design_iir_lowpass_high_order_chebyshev2_method,
        ),
        ("elliptic", D::design_iir_lowpass_high_order_elliptic_method),
    ];
    for (f0, width) in [(1_000.0, 0.02), (8_000.0, 0.1), (20_000.0, 0.05)] {
        for (pass_db, stop_db) in [(-0.1, -80.0), (-1.0, -40.0), (-3.0, -100.0), (-0.01, -20.0)] {
            let half = 0.5 * width * FS;
            let mut orders = Vec::new();
            for (name, design) in designs {
                let what = format!("{name} {f0} {width} {pass_db} {stop_db}");
                let s = design(f0, FS, width, pass_db, stop_db).unwrap();
                assert_stable(&s);
                let gain = cascade_gain(&s);
                let lowest = -worst(&gain, 0.0, f0 - half, |g| -db(g));
                let highest = worst(&gain, 0.0, f0 - half, |g| g);
                assert!(
                    lowest >= pass_db - 1e-6,
                    "{what}: passband down to {lowest} dB"
                );
                assert!(highest <= 1.0 + 1e-6, "{what}: passband up to {highest}");
                let stop = db(worst(&gain, f0 + half, FS / 2.0, |g| g));
                assert!(stop <= stop_db + 1e-6, "{what}: stopband {stop} dB");
                orders.push(s.iter().map(IirCoefficients::order).sum::<usize>());
            }
            let [butterworth, cheb1, cheb2, elliptic] = orders[..] else {
                unreachable!()
            };
            assert_eq!(cheb1, cheb2);
            assert!(elliptic <= cheb1 && cheb1 <= butterworth, "{orders:?}");
        }
    }
    // Known minimum orders for a digital 0.2/0.3 (of Nyquist) 1 dB / 40 dB low-pass.
    let order = |design: BandDesign| {
        let s = design(6_000.0, FS, 0.05, -1.0, -40.0).unwrap();
        s.iter().map(IirCoefficients::order).sum::<usize>()
    };
    let orders = designs.map(|(_, d)| order(d));
    assert_eq!(orders, [12, 6, 6, 4], "{orders:?}");
}

#[test]
fn b3_polyphase_allpass_method_meets_the_specification() {
    for (width, amplitude) in [
        (0.3, -20.0),
        (0.1, -60.0),
        (0.05, -80.0),
        (0.01, -100.0),
        (0.002, -120.0),
    ] {
        let s = D::design_iir_lowpass_half_band_polyphase_allpass_method(width, amplitude).unwrap();
        let half = 0.5 * width * FS;
        let gain = |f| s.magnitude_for_frequency(f, FS);
        let (pass, stop) = ripples(gain, 12_000.0 - half, 12_000.0 + half, FS);
        let limit = 10.0_f64.powf(amplitude / 20.0);
        assert!(
            stop <= limit * 1.001,
            "{width} {amplitude}: {} dB",
            db(stop)
        );
        assert!(pass <= limit * limit + 1e-9, "{width} {amplitude}: {pass}");
        assert!(stop > limit * 0.01, "not over-designed: {} dB", db(stop));
        let sections = s.direct_path().len() + s.delayed_path().len() - 1;
        assert_eq!(sections, s.alpha().len());
        assert!(s.alpha().iter().all(|a| *a > 0.0 && *a < 1.0));
    }
}

/// Details the spec leaves open; the crate's `AGENTS.md` lists them for the parity harness.
#[test]
fn b3_iir_conventions_syrp_choice() {
    // `frequency` is the middle of the transition band; the passband edge is met exactly.
    let s = D::design_iir_lowpass_high_order_butterworth_method_for_bands(
        8_000.0, FS, 0.1, -2.0, -50.0,
    )
    .unwrap();
    assert!((db(cascade_gain(&s)(5_600.0)) + 2.0).abs() < 1e-9);
    // An even-order equiripple passband starts at the bottom of a ripple: no gain above 1.
    let s =
        D::design_iir_lowpass_high_order_elliptic_method(6_000.0, FS, 0.05, -1.0, -40.0).unwrap();
    assert_eq!(s.len(), 2);
    assert!((db(cascade_gain(&s)(0.0)) + 1.0).abs() < 1e-9);
}

#[test]
fn b3_unusable_iir_specifications_are_coded_errors() {
    let code = |r: Result<Vec<IirCoefficients<f64>>, FilterError>| {
        r.unwrap_err().code().as_str().to_owned()
    };
    let bands = |f, p, s| D::design_iir_lowpass_high_order_elliptic_method(f, FS, 0.1, p, s);
    assert_eq!(code(bands(9_000.0, -3.0, -3.0)), "SYRP-DSP-0006");
    assert_eq!(code(bands(9_000.0, 0.0, -30.0)), "SYRP-DSP-0006");
    assert_eq!(
        code(bands(23_000.0, -1.0, -30.0)),
        "SYRP-DSP-0005",
        "edge above Nyquist"
    );
    let order = |n| D::design_iir_lowpass_high_order_butterworth_method(9_000.0, FS, n);
    assert_eq!(code(order(0)), "SYRP-DSP-0006");
    assert_eq!(code(order(usize::MAX)), "SYRP-DSP-0006");
    for db in [0.0, 6.0, f64::NAN, f64::NEG_INFINITY] {
        let s = D::design_iir_lowpass_half_band_polyphase_allpass_method(0.1, db);
        assert_eq!(s.unwrap_err().code().as_str(), "SYRP-DSP-0006");
    }
}
