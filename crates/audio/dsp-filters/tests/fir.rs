// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.1-11 B2 (FIR) and B7 for it.

mod common;

use common::{
    SAMPLE_RATES, assert_filter_profile, assert_lanes_match, audio_band, dtft, noise, run, spec,
};
use proptest::prelude::*;
use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_dsp_core::{Complex, DspProcessor, ProcessContext, ProcessorDuplicator};
use syrp_dsp_filters::{
    CoefficientsPublisher, CoefficientsSource, FilterError, FirCoefficients, FirFilter,
};
use syrp_error::Diagnostic;
use syrp_rt::no_alloc;
use syrp_simd::{F32x4, F32x8, F64x4};

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

fn taps(seed: u64, n: usize) -> FirCoefficients<f32> {
    FirCoefficients::from_vec(noise(seed, n)).unwrap()
}

#[test]
fn b2_measured_response_matches_the_coefficients() {
    let c = FirCoefficients::from_vec(noise::<f64>(1, 37)).unwrap();
    let mut h = vec![0.0; 200];
    h[0] = 1.0;
    run::<f64>(&mut FirFilter::new(c.clone()).unwrap(), &mut h, 1, 16);
    assert_eq!(&h[..37], c.taps(), "the impulse response is the taps");
    assert!(h[37..].iter().all(|&x| x == 0.0));
    let frequencies: Vec<f64> = audio_band().collect();
    let (mut gains, mut phases) = (vec![0.0; 61], vec![0.0; 61]);
    for fs in SAMPLE_RATES {
        c.magnitudes_for_frequencies(&frequencies, &mut gains, fs);
        c.phases_for_frequencies(&frequencies, &mut phases, fs);
        for ((&f, &gain), &phase) in frequencies.iter().zip(&gains).zip(&phases) {
            assert_eq!(gain, c.magnitude_for_frequency(f, fs));
            let expected = Complex::from_polar(gain, phase);
            assert_filter_profile(dtft(&h, f, fs), expected, &format!("{f} Hz at {fs}"));
        }
    }
}

proptest! {
    #[test]
    fn b2_output_is_the_direct_convolution(
        n in 1..70_usize, seed in any::<u64>(), block in 1..100_usize,
    ) {
        let h = noise::<f64>(seed, n);
        let x = noise::<f64>(seed ^ 1, 250);
        let mut y = x.clone();
        let mut filter = FirFilter::<f64>::new(FirCoefficients::new(&h).unwrap()).unwrap();
        run(&mut filter, &mut y, 1, block);
        for (t, &y) in y.iter().enumerate() {
            let expected: f64 = (0..n.min(t + 1)).map(|k| h[k] * x[t - k]).sum();
            prop_assert!((y - expected).abs() < 1e-12, "sample {}", t);
        }
    }

    #[test]
    fn b7_fir_lane_packs_equal_scalar(
        n in 1..70_usize, seed in any::<u64>(), block in 1..200_usize,
    ) {
        let c = taps(seed, n);
        let scalar = || FirFilter::new(c.clone()).unwrap();
        assert_lanes_match::<F32x4, _, _>(|| FirFilter::new(c.clone()).unwrap(), scalar, seed, block);
        assert_lanes_match::<F32x8, _, _>(|| FirFilter::new(c.clone()).unwrap(), scalar, seed, block);
        let c = FirCoefficients::from_vec(noise::<f64>(seed, n)).unwrap();
        let make = || FirFilter::new(c.clone()).unwrap();
        assert_lanes_match::<F64x4, _, _>(make, || FirFilter::new(c.clone()).unwrap(), seed, block);
    }
}

#[test]
fn b2_published_taps_take_over_with_the_history_kept() {
    let (short, long) = (taps(1, 3), taps(2, 20));
    let input: Vec<f32> = noise(3, 128);
    let mut publisher = CoefficientsPublisher::with_max_state_size(short, 20);
    let mut filter = FirFilter::<f32>::new(publisher.source()).unwrap();
    let mut out = input.clone();
    run(&mut filter, &mut out[..64], 1, 64);
    publisher.publish(long.clone()).unwrap();
    no_alloc(|| run(&mut filter, &mut out[64..], 1, 64));
    let mut expected = input;
    run(
        &mut FirFilter::<f32>::new(long.clone()).unwrap(),
        &mut expected,
        1,
        64,
    );
    assert_eq!(
        out[64..],
        expected[64..],
        "as if the long filter had always run"
    );

    let error = publisher.publish(taps(4, 21)).unwrap_err();
    assert!(matches!(error, FilterError::StateTooLarge { .. }));
    assert_eq!(error.code().as_str(), "SYRP-DSP-0008");
    assert_eq!(
        publisher.current(),
        &long,
        "a rejected set is not published"
    );
}

#[test]
fn b2_set_coefficients_grows_the_history() {
    let mut f = FirFilter::<f32>::new(taps(1, 2)).unwrap();
    f.set_coefficients(taps(2, 40)).unwrap();
    let mut impulse = vec![0.0; 40];
    impulse[0] = 1.0;
    run(&mut f, &mut impulse, 1, 7);
    assert_eq!(impulse, taps(2, 40).taps());
}

#[test]
fn b2_bypass_passes_audio_and_keeps_the_history_running() {
    let input: Vec<f32> = noise(5, 64);
    let (mut a, mut b) = (
        FirFilter::<f32>::new(taps(6, 30)).unwrap(),
        FirFilter::<f32>::new(taps(6, 30)).unwrap(),
    );
    let (mut wet, mut dry) = (input.clone(), vec![0.0; 64]);
    run(&mut a, &mut wet, 1, 64);
    let mut ctx = ProcessContext::non_replacing(
        AudioBlock::new(&input, 1, 64, 64).unwrap(),
        AudioBlockMut::new(&mut dry, 1, 64, 64).unwrap(),
    );
    ctx.set_bypassed(true);
    b.process(&mut ctx);
    assert_eq!(dry, input);
    assert_eq!(a.process_sample(0.5), b.process_sample(0.5));
    b.reset();
    run(&mut b, &mut dry, 1, 64);
    assert_eq!(dry, wet, "reset clears the history");
}

/// Choices the spec leaves open; the crate's `AGENTS.md` lists them for the parity harness.
#[test]
fn b2_normalise_and_latency_syrp_choice() {
    let mut c = FirCoefficients::new(&[1.0_f64, 2.0, 1.0]).unwrap();
    c.normalise();
    assert_eq!(c.taps(), &[1.0 / 6.0, 2.0 / 6.0, 1.0 / 6.0]);
    let mut silent = FirCoefficients::new(&[0.0_f32; 3]).unwrap();
    silent.normalise();
    assert_eq!(silent.taps(), &[0.0; 3]);
    // The structure adds no latency; the design's own delay is reported by the coefficients.
    assert_eq!(
        FirFilter::<f64>::new(c.clone()).unwrap().latency_samples(),
        0
    );
    assert_eq!(c.group_delay_samples(), Some(1.0));
    let odd = FirCoefficients::new(&[1.0_f32, 0.0, 0.0, -1.0]).unwrap();
    assert_eq!(odd.group_delay_samples(), Some(1.5));
}

#[test]
fn b2_unusable_taps_are_coded_errors() {
    for bad in [&[][..], &[1.0, f32::NAN], &[f32::INFINITY]] {
        let error = FirCoefficients::new(bad).unwrap_err();
        assert_eq!(error.code().as_str(), "SYRP-DSP-0007");
    }
    let huge = CoefficientsPublisher::with_max_state_size(taps(1, 1), usize::MAX).source();
    let error = FirFilter::<f32>::new(huge).unwrap_err();
    assert_eq!(error.code().as_str(), "SYRP-DSP-0001");
    let huge = CoefficientsPublisher::with_max_state_size(taps(1, 1), usize::MAX).source();
    let mut duplicated = ProcessorDuplicator::new(huge, FirFilter::<f32>::default);
    let error = duplicated.prepare(&spec(48_000.0, 2)).unwrap_err();
    assert_eq!(error.code().as_str(), "SYRP-DSP-0001");
}

#[test]
fn b7_fir_audio_calls_are_allocation_free() {
    let next = CoefficientsSource::from(taps(1, 9));
    let mut filter = FirFilter::<F32x8>::new(taps(2, 33)).unwrap();
    let source = CoefficientsSource::from(taps(3, 12));
    let mut duplicated = ProcessorDuplicator::new(source, FirFilter::<F32x8>::default);
    duplicated.prepare(&spec(48_000.0, 11)).unwrap();
    let mut data: Vec<f32> = noise(4, 11 * 128);
    let mut expected = data.clone();
    for channel in expected.chunks_mut(128) {
        run(
            &mut FirFilter::<f32>::new(taps(3, 12)).unwrap(),
            channel,
            1,
            50,
        );
    }
    let old = no_alloc(|| {
        run(&mut duplicated, &mut data, 11, 50);
        let old = filter.set_coefficients(next).unwrap();
        filter.update_coefficients();
        filter.process_sample(F32x8::from_array([0.5; 8]));
        DspProcessor::reset(&mut filter);
        old
    });
    assert_eq!(old.current().order(), 32);
    assert_eq!(data, expected);
}
