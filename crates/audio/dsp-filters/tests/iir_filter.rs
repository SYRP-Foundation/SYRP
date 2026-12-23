// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.1-11 B1 (the filter) and B7 for it: response, sharing, bypass, lanes, allocation.

mod common;

use std::sync::Arc;

use common::{SAMPLE_RATES, assert_filter_profile, audio_band, dtft, run, spec};
use proptest::prelude::*;
use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_dsp_core::{
    Complex, DspFloat, DspProcessor, DspSample, ProcessContext, ProcessorDuplicator,
};
use syrp_dsp_filters::{
    BUTTERWORTH_Q, CoefficientsPublisher, CoefficientsSource, IirCoefficients, IirFilter,
};
use syrp_rt::no_alloc;
use syrp_simd::{F32x4, F32x8, F64x2, F64x4};
use syrp_testkit::NoiseRng;

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

fn noise(seed: u64, len: usize) -> Vec<f32> {
    let mut v = vec![0.0; len];
    NoiseRng::new(seed).fill_noise(&mut v, 1.0);
    v
}

fn low_pass(hz: f64) -> IirCoefficients<f32> {
    IirCoefficients::make_low_pass(48_000.0, hz, BUTTERWORTH_Q).unwrap()
}

#[test]
fn b1_measured_response_matches_the_coefficients() {
    for fs in SAMPLE_RATES {
        for c in [
            IirCoefficients::<f64>::make_first_order_all_pass(fs, 900.0).unwrap(),
            IirCoefficients::make_low_pass(fs, 1_000.0, 2.0).unwrap(),
            IirCoefficients::make_peak_filter(fs, 8_000.0, 1.0, 0.2).unwrap(),
            // Third order: the general path.
            IirCoefficients::new(&[0.1, 0.2, 0.0, 0.3], &[1.0, -0.5, 0.2, -0.1]).unwrap(),
        ] {
            let mut h = vec![0.0; 8_192];
            h[0] = 1.0;
            run::<f64>(&mut IirFilter::new(c), &mut h, 1, 512);
            for f in audio_band() {
                let expected = Complex::from_polar(
                    c.magnitude_for_frequency(f, fs),
                    c.phase_for_frequency(f, fs),
                );
                assert_filter_profile(dtft(&h, f, fs), expected, &format!("{c:?} {f} Hz"));
            }
        }
    }
}

#[test]
fn b1_publisher_swaps_coefficients_at_the_next_block() {
    let mut publisher = CoefficientsPublisher::new(low_pass(200.0));
    let mut filters = [
        IirFilter::<f32>::new(publisher.source()),
        IirFilter::new(publisher.source()),
    ];
    let mut expected = IirFilter::<f32>::new(low_pass(200.0));
    let input = noise(1, 1_024);
    let mut reference = input.clone();
    run(&mut expected, &mut reference[..512], 1, 64);
    drop(expected.set_coefficients(low_pass(5_000.0)));
    run(&mut expected, &mut reference[512..], 1, 64);

    let mut outputs = [input.clone(), input];
    for (f, out) in filters.iter_mut().zip(&mut outputs) {
        run(f, &mut out[..512], 1, 64);
    }
    publisher.publish(low_pass(5_000.0)).unwrap();
    for (f, out) in filters.iter_mut().zip(&mut outputs) {
        assert_eq!(
            f.coefficients(),
            &low_pass(200.0),
            "not before the next block"
        );
        run(f, &mut out[512..], 1, 64);
        assert_eq!(f.coefficients(), &low_pass(5_000.0));
        assert_eq!(out, &reference, "the state carries over");
    }
    assert_eq!(publisher.collect(), 2);
}

#[test]
fn b1_the_audio_thread_never_frees_or_locks_when_swapping() {
    let mut publisher = CoefficientsPublisher::new(low_pass(100.0));
    let mut filter = IirFilter::<F32x8>::new(publisher.source());
    let worker = std::thread::spawn(move || {
        let mut data = noise(2, 8 * 64);
        for _ in 0..2_000 {
            no_alloc(|| run(&mut filter, &mut data, 8, 64));
        }
        assert!(data.iter().all(|x| x.is_finite()));
        filter
    });
    for i in 0..500 {
        publisher.publish(low_pass(100.0 + f64::from(i))).unwrap();
    }
    let mut filter = worker.join().unwrap();
    publisher.collect();
    filter.update_coefficients();
    assert_eq!(filter.coefficients(), publisher.current());
}

#[test]
fn b1_dropped_sources_are_forgotten_and_share_one_allocation() {
    let shared = Arc::new(low_pass(300.0));
    let filters = [(); 3].map(|()| IirFilter::<f32>::new(Arc::clone(&shared)));
    assert_eq!(Arc::strong_count(&shared), 4);
    drop(filters);
    assert_eq!(Arc::strong_count(&shared), 1);
    let mut publisher = CoefficientsPublisher::new(low_pass(300.0));
    let kept = publisher.source();
    drop([publisher.source(), publisher.source()]);
    publisher.publish(low_pass(400.0)).unwrap();
    assert!(format!("{publisher:?}").contains("sources: 1"));
    drop(publisher);
    // The last published set outlives its publisher.
    let mut filter = IirFilter::<f32>::new(kept);
    filter.update_coefficients();
    assert_eq!(filter.coefficients(), &low_pass(400.0));
}

#[test]
fn b1_state_left_by_a_higher_order_does_not_return() {
    let high = IirCoefficients::new(&[1.0_f32, 1.0, 1.0, 1.0], &[1.0]).unwrap();
    let mut f = IirFilter::<f32>::new(high);
    f.process_sample(1.0);
    drop(f.set_coefficients(IirCoefficients::default()));
    assert_eq!(f.process_sample(0.0), 0.0);
    drop(f.set_coefficients(high));
    assert_eq!([0.0; 3].map(|x| f.process_sample(x)), [0.0; 3]);
}

#[test]
fn b1_snap_to_zero_clears_decayed_state_only() {
    let mut f = IirFilter::<f32>::new(IirCoefficients::new(&[1.0], &[1.0, -0.99]).unwrap());
    f.process_sample(1e-10);
    f.snap_to_zero();
    assert!(f.process_sample(0.0) > 0.0);
    let mut silence = vec![0.0; 4_096];
    run(&mut f, &mut silence, 1, 256);
    assert_eq!(silence[4_095], 0.0);
}

#[test]
fn b1_bypass_passes_audio_and_keeps_the_state_running() {
    let input = noise(3, 256);
    let (mut a, mut b) = (
        IirFilter::<f32>::new(low_pass(500.0)),
        IirFilter::new(low_pass(500.0)),
    );
    let (mut wet, mut dry) = (input.clone(), vec![0.0; 256]);
    run(&mut a, &mut wet, 1, 256);
    let mut ctx = ProcessContext::non_replacing(
        AudioBlock::new(&input, 1, 256, 256).unwrap(),
        AudioBlockMut::new(&mut dry, 1, 256, 256).unwrap(),
    );
    ctx.set_bypassed(true);
    b.process(&mut ctx);
    assert_eq!(dry, input);
    assert_eq!(a.process_sample(0.5), b.process_sample(0.5));
    b.reset();
    let mut again = input;
    run(&mut b, &mut again, 1, 100);
    assert_eq!(again, wet, "reset clears the state");
}

/// Every lane count gives the scalar filter's samples, bit for bit.
fn lanes_match<S: DspSample<Element: DspFloat>>(
    c: IirCoefficients<S::Element>,
    seed: u64,
    block: usize,
) {
    let channels = S::LANES;
    let frames = 300;
    let input: Vec<S::Element> = noise(seed, channels * frames)
        .iter()
        .map(|&x| S::Element::from_f64(x.into()))
        .collect();
    let mut packed = input.clone();
    run::<S>(&mut IirFilter::new(c), &mut packed, channels, block);
    let mut scalar = input;
    for channel in scalar.chunks_mut(frames) {
        run::<S::Element>(&mut IirFilter::new(c), channel, 1, block);
    }
    assert!(packed == scalar, "{c:?}");
}

proptest! {
    #[test]
    fn b7_iir_lane_packs_equal_scalar(
        f in 10.0..23_000.0_f64, q in 0.1..20.0_f64, gain in 0.05..20.0_f64,
        seed in any::<u64>(), block in 1..200_usize,
    ) {
        let c = IirCoefficients::make_peak_filter(48_000.0, f, q, gain).unwrap();
        lanes_match::<F32x4>(c, seed, block);
        lanes_match::<F32x8>(c, seed, block);
        let c = IirCoefficients::make_high_pass(48_000.0, f, q).unwrap();
        lanes_match::<F64x2>(c, seed, block);
        lanes_match::<F64x4>(c, seed, block);
        let c = IirCoefficients::new(&[0.3, 0.1, 0.4, 0.2], &[1.0, 0.1, -0.2, 0.3]).unwrap();
        lanes_match::<F32x8>(c, seed, block);
    }
}

#[test]
fn b7_duplicated_filters_and_partial_packs_equal_scalar() {
    let input = noise(9, 11 * 200);
    let mut expected = input.clone();
    for channel in expected.chunks_mut(200) {
        run::<f32>(&mut IirFilter::new(low_pass(700.0)), channel, 1, 64);
    }
    let state = CoefficientsSource::from(low_pass(700.0));
    let mut duplicated = ProcessorDuplicator::new(state, IirFilter::<F32x8>::default);
    duplicated.prepare(&spec(48_000.0, 11)).unwrap();
    let mut data = input.clone();
    no_alloc(|| run(&mut duplicated, &mut data, 11, 64));
    assert_eq!(data, expected);
    let mut three = input[..600].to_vec();
    run::<F32x8>(&mut IirFilter::new(low_pass(700.0)), &mut three, 3, 64);
    assert_eq!(three, expected[..600]);
}

#[test]
fn b7_iir_audio_calls_are_allocation_free() {
    let next = CoefficientsSource::from(low_pass(50.0));
    let mut filter = IirFilter::<F32x4>::new(low_pass(900.0));
    let mut data = noise(4, 4 * 128);
    let old = no_alloc(|| {
        run(&mut filter, &mut data, 4, 128);
        let old = filter.set_coefficients(next);
        filter.update_coefficients();
        filter.process_sample(F32x4::from_array([0.5; 4]));
        filter.snap_to_zero();
        DspProcessor::reset(&mut filter);
        // Designs do not allocate either.
        assert!(IirCoefficients::<f32>::make_notch(48_000.0, 60.0, 9.0).is_ok());
        old
    });
    assert_eq!(old.current(), &low_pass(900.0));
}
