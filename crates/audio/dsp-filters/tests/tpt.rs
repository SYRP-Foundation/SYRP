// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.1-11 B4 (state-variable and first-order filters) and B7 for them.

mod common;

use std::f64::consts::PI;

use common::{SAMPLE_RATES, assert_filter_profile, audio_band, dtft, noise, run, spec};
use proptest::prelude::*;
use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_dsp_core::{Complex, DspProcessor, DspSample, ProcessContext, ProcessorDuplicator};
use syrp_dsp_filters::{
    BUTTERWORTH_Q, CoefficientsPublisher, CoefficientsSource, FirstOrderTptFilter,
    FirstOrderTptFilterType as First, StateVariableFilter, StateVariableParameters,
    StateVariableTptFilter, StateVariableTptFilterType as Svf,
};
use syrp_error::Diagnostic;
use syrp_rt::no_alloc;
use syrp_simd::{F32x4, F32x8, F64x4};

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

type C = Complex<f64>;

const SVF_TYPES: [Svf; 3] = [Svf::LowPass, Svf::BandPass, Svf::HighPass];
const FIRST_TYPES: [First; 3] = [First::LowPass, First::HighPass, First::AllPass];

/// Checks the measured response of `p` against `prototype(s)`, `s = j` at `f0`.
fn check_response(
    p: &mut impl DspProcessor<f64>,
    fs: f64,
    f0: f64,
    what: &str,
    prototype: impl Fn(C) -> C,
) {
    let mut h = vec![0.0; 32_768];
    h[0] = 1.0;
    run(p, &mut h, 1, 512);
    for f in audio_band() {
        let s = C::new(0.0, (PI * f / fs).tan() / (PI * f0 / fs).tan());
        assert_filter_profile(
            dtft(&h, f, fs),
            prototype(s),
            &format!("{what} {f} Hz at {fs}"),
        );
    }
}

#[test]
fn b4_state_variable_responses_match_their_prototypes() {
    for fs in SAMPLE_RATES {
        for (f0, q) in [(100.0, 2.0), (3_000.0, BUTTERWORTH_Q), (15_000.0, 0.4)] {
            for kind in SVF_TYPES {
                let prototype = |s: C| {
                    let d = s * s + s / q + 1.0;
                    match kind {
                        Svf::LowPass => C::new(1.0, 0.0) / d,
                        Svf::BandPass => s / d,
                        _ => s * s / d,
                    }
                };
                let mut f = StateVariableTptFilter::<f64>::new();
                f.prepare(&spec(fs, 1)).unwrap();
                f.set_type(kind);
                f.set_cutoff_frequency(f0);
                f.set_resonance(q);
                check_response(&mut f, fs, f0, &format!("TPT {kind:?}"), prototype);
                let p = StateVariableParameters::new(kind, fs, f0, q).unwrap();
                let mut f = StateVariableFilter::<f64>::new(p);
                check_response(&mut f, fs, f0, &format!("legacy {kind:?}"), prototype);
            }
        }
    }
}

#[test]
fn b4_first_order_responses_match_their_prototypes() {
    for fs in SAMPLE_RATES {
        for f0 in [50.0, 3_000.0, 18_000.0] {
            for kind in FIRST_TYPES {
                let mut f = FirstOrderTptFilter::<f64>::new();
                f.set_type(kind);
                f.set_cutoff_frequency(f0);
                f.prepare(&spec(fs, 1)).unwrap();
                check_response(&mut f, fs, f0, &format!("{kind:?}"), |s| match kind {
                    First::LowPass => C::new(1.0, 0.0) / (s + 1.0),
                    First::HighPass => s / (s + 1.0),
                    _ => (-s + 1.0) / (s + 1.0),
                });
            }
        }
    }
}

proptest! {
    /// The integrators are passive: with any modulation, their energy cannot grow by itself.
    #[test]
    fn b4_audio_rate_modulation_stays_finite_and_bounded(
        seed in any::<u64>(), kind in 0..3_usize, max_q in 0.5..50.0_f32,
    ) {
        let r = noise::<f32>(seed, 3 * 4_000);
        let mut svf = StateVariableTptFilter::<f32>::new();
        svf.prepare(&spec(48_000.0, 1)).unwrap();
        svf.set_type(SVF_TYPES[kind]);
        let mut first = FirstOrderTptFilter::<f32>::new();
        first.prepare(&spec(48_000.0, 1)).unwrap();
        first.set_type(FIRST_TYPES[kind]);
        for (n, v) in r.chunks(3).enumerate() {
            // Silence in the second half: whatever is stored has to die away.
            let x = if n < 2_000 { v[0] } else { 0.0 };
            let hz = 12_000.0 * (1.0 + v[1]) + 5.0;
            svf.set_cutoff_frequency(hz);
            svf.set_resonance(0.05 + max_q * v[2].abs());
            first.set_cutoff_frequency(hz);
            let (y, z) = (svf.process_sample(0, x), first.process_sample(0, x));
            prop_assert!(y.is_finite() && y.abs() < 1e4, "sample {}: {}", n, y);
            prop_assert!(z.is_finite() && z.abs() < 1e4, "sample {}: {}", n, z);
            if n == 3_999 {
                prop_assert!(y.abs() < 1e-3 && z.abs() < 1e-3, "{} {} did not decay", y, z);
            }
        }
    }

    #[test]
    fn b7_tpt_lane_packs_equal_scalar(
        hz in 5.0..23_900.0_f64, q in 0.1..30.0_f64, seed in any::<u64>(),
        block in 1..200_usize, kind in 0..3_usize,
    ) {
        fn svf<S: DspSample<Element: syrp_dsp_core::DspFloat>>(
            hz: f64, q: f64, kind: Svf,
        ) -> StateVariableTptFilter<S> {
            use syrp_dsp_core::DspFloat;
            let mut f = StateVariableTptFilter::new();
            f.set_type(kind);
            f.set_cutoff_frequency(S::splat(S::Element::from_f64(hz)));
            f.set_resonance(S::splat(S::Element::from_f64(q)));
            f
        }
        // Eleven channels: a full pack and a partial one.
        let kind = SVF_TYPES[kind];
        let mut scalar = noise::<f32>(seed, 11 * 300);
        let (mut four, mut eight) = (scalar.clone(), scalar.clone());
        fn go<S: DspSample>(mut p: impl DspProcessor<S>, d: &mut [S::Element], block: usize) {
            p.prepare(&spec(48_000.0, 11)).unwrap();
            run(&mut p, d, 11, block);
        }
        go(svf::<f32>(hz, q, kind), &mut scalar, block);
        go(svf::<F32x4>(hz, q, kind), &mut four, block);
        go(svf::<F32x8>(hz, q, kind), &mut eight, block);
        prop_assert!(scalar == four && scalar == eight);

        let mut scalar = noise::<f64>(seed, 11 * 300);
        let mut packed = scalar.clone();
        let (mut a, mut b) = (FirstOrderTptFilter::<f64>::new(), FirstOrderTptFilter::<F64x4>::new());
        a.set_cutoff_frequency(hz);
        b.set_cutoff_frequency(F64x4::from_array([hz; 4]));
        a.set_type(First::AllPass);
        b.set_type(First::AllPass);
        go(a, &mut scalar, block);
        go(b, &mut packed, block);
        prop_assert!(scalar == packed);

        let p = StateVariableParameters::<f32>::new(kind, 48_000.0, hz, q).unwrap();
        let source = CoefficientsSource::from(p);
        let mut scalar = noise::<f32>(seed, 11 * 300);
        let mut packed = scalar.clone();
        for channel in scalar.chunks_mut(300) {
            run(&mut StateVariableFilter::<f32>::new(p), channel, 1, block);
        }
        go(ProcessorDuplicator::new(source, StateVariableFilter::<F32x8>::default), &mut packed, block);
        prop_assert!(scalar == packed);
    }
}

#[test]
fn b4_lanes_can_have_their_own_parameters() {
    let (hz, q) = ([100.0, 1_000.0, 5_000.0, 15_000.0], [0.5, 0.7, 3.0, 9.0]);
    let mut pack = StateVariableTptFilter::<F32x4>::new();
    pack.prepare(&spec(48_000.0, 4)).unwrap();
    pack.set_cutoff_frequency(F32x4::from_array(hz));
    pack.set_resonance(F32x4::from_array(q));
    let mut input = noise::<f32>(7, 4 * 256);
    let mut expected = input.clone();
    for (l, channel) in expected.chunks_mut(256).enumerate() {
        let mut f = StateVariableTptFilter::<f32>::new();
        f.prepare(&spec(48_000.0, 1)).unwrap();
        f.set_cutoff_frequency(hz[l]);
        f.set_resonance(q[l]);
        run(&mut f, channel, 1, 256);
    }
    run(&mut pack, &mut input, 4, 256);
    assert_eq!(input, expected);
}

#[test]
fn b4_out_of_range_parameters_are_held_to_the_range() {
    let output = |hz: f32, q: f32| {
        let mut f = StateVariableTptFilter::<f32>::new();
        f.prepare(&spec(48_000.0, 1)).unwrap();
        f.set_cutoff_frequency(hz);
        f.set_resonance(q);
        let mut x = noise::<f32>(1, 512);
        run(&mut f, &mut x, 1, 512);
        assert!(x.iter().all(|x| x.is_finite()), "{hz} {q}");
        x
    };
    assert_eq!(output(1e9, 1.0), output(0.499 * 48_000.0, 1.0));
    assert_eq!(output(f32::NAN, 1.0), output(-5.0, 1.0));
    assert_eq!(output(500.0, -1.0), output(500.0, 1e-3));
    output(500.0, f32::NAN);
}

#[test]
fn b4_legacy_parameters_are_validated_and_swapped_live() {
    let mut p = StateVariableParameters::<f32>::default();
    let before = p;
    let error = p
        .set_cut_off_frequency(48_000.0, 24_000.0, 1.0)
        .unwrap_err();
    assert_eq!(error.code().as_str(), "SYRP-DSP-0005");
    let error = p.set_cut_off_frequency(48_000.0, 100.0, 0.0).unwrap_err();
    assert_eq!(error.code().as_str(), "SYRP-DSP-0006");
    assert_eq!(p, before);
    let mut publisher = CoefficientsPublisher::new(p);
    let mut f = StateVariableFilter::<f32>::new(publisher.source());
    p.set_cut_off_frequency(48_000.0, 9_000.0, 2.0).unwrap();
    publisher.publish(p).unwrap();
    let mut out = noise::<f32>(2, 128);
    let mut expected = out.clone();
    no_alloc(|| run(&mut f, &mut out, 1, 64));
    run(
        &mut StateVariableFilter::<f32>::new(p),
        &mut expected,
        1,
        64,
    );
    assert_eq!(out, expected);
}

#[test]
fn b4_bypass_reset_and_failed_prepare() {
    let input = noise::<f32>(3, 64);
    let make = || {
        let mut f = StateVariableTptFilter::<f32>::new();
        f.prepare(&spec(48_000.0, 1)).unwrap();
        f
    };
    let (mut a, mut b, mut wet, mut dry) = (make(), make(), input.clone(), vec![0.0; 64]);
    run(&mut a, &mut wet, 1, 64);
    let mut ctx = ProcessContext::non_replacing(
        AudioBlock::new(&input, 1, 64, 64).unwrap(),
        AudioBlockMut::new(&mut dry, 1, 64, 64).unwrap(),
    );
    ctx.set_bypassed(true);
    b.process(&mut ctx);
    assert_eq!(dry, input);
    assert_eq!(a.process_sample(0, 0.5), b.process_sample(0, 0.5));
    b.reset();
    run(&mut b, &mut dry, 1, 64);
    assert_eq!(dry, wet);
    let error = b.prepare(&spec(48_000.0, usize::MAX)).unwrap_err();
    assert_eq!(error.code().as_str(), "SYRP-DSP-0001");
}

#[test]
fn b7_tpt_audio_calls_are_allocation_free() {
    let mut svf = StateVariableTptFilter::<F32x8>::new();
    let mut first = FirstOrderTptFilter::<F32x8>::new();
    let mut legacy = StateVariableFilter::<F32x8>::default();
    svf.prepare(&spec(48_000.0, 11)).unwrap();
    first.prepare(&spec(48_000.0, 11)).unwrap();
    let mut data = noise::<f32>(4, 11 * 128);
    no_alloc(|| {
        run(&mut svf, &mut data, 11, 50);
        run(&mut first, &mut data, 11, 50);
        run(&mut legacy, &mut data[..8 * 128], 8, 50);
        let x = F32x8::from_array([0.1; 8]);
        svf.set_type(Svf::HighPass);
        svf.set_cutoff_frequency(x);
        svf.set_resonance(x);
        first.set_type(First::HighPass);
        first.set_cutoff_frequency(x);
        svf.process_sample(1, x);
        first.process_sample(1, x);
        legacy.process_sample(x);
        svf.snap_to_zero();
        first.snap_to_zero();
        legacy.snap_to_zero();
        legacy.update_parameters();
        svf.reset();
        first.reset();
        DspProcessor::reset(&mut legacy);
    });
    assert!(data.iter().all(|x| x.is_finite()));
}
