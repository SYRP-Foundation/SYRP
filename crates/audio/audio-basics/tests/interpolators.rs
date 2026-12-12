// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.1-16 B1, B2 and B5.

use proptest::prelude::*;
use syrp_audio_basics::interpolators::*;
use syrp_rt::{GuardedAllocator, RtSafe, no_alloc};
use syrp_simd::F32x4;

#[global_allocator]
static ALLOC: GuardedAllocator = GuardedAllocator;

fn chunks<K: Kernel>(ratio: f64, sizes: &[usize]) {
    let input: Vec<f32> = (0..1600).map(|i| (i as f32 * 0.13).sin()).collect();
    let mut interp = Interpolator::<K>::new();
    let mut expected = vec![0.0; sizes.iter().sum()];
    let used = interp.process(ratio, &input, &mut expected);
    interp.reset();
    let mut actual = Vec::new();
    let mut cursor = 0;
    for &size in sizes {
        let start = actual.len();
        actual.resize(start + size, 0.0);
        cursor += interp.process(ratio, &input[cursor..], &mut actual[start..]);
    }
    assert_eq!(cursor, used);
    assert_eq!(actual, expected);
}

proptest! {
    #[test]
    fn b1_random_chunks_match_one_call(ratio in 0.125..3.0_f64, sizes in prop::collection::vec(0..32_usize, 1..17)) {
        chunks::<ZeroOrderHold>(ratio, &sizes);
        chunks::<Linear>(ratio, &sizes);
        chunks::<CatmullRom>(ratio, &sizes);
        chunks::<Lagrange>(ratio, &sizes);
        chunks::<WindowedSinc>(ratio, &sizes);
    }
}

#[test]
fn b1_consumption_and_wrapping() {
    let mut i = Interpolator::<ZeroOrderHold>::new();
    let mut out = [0.0; 6];
    assert_eq!(i.process_wrapping(0.5, &[1.0, 2.0], &mut out), 3);
    assert_eq!(out, [1.0, 1.0, 2.0, 2.0, 1.0, 1.0]);
    i.reset();
    assert_eq!(i.process(2.0, &[1.0, 2.0, 3.0], &mut out), 3);
    assert_eq!(out, [1.0, 3.0, 0.0, 0.0, 0.0, 0.0]);
    assert_eq!(i.process_wrapping(1.0, &[], &mut out), 0);
    assert_eq!(out, [0.0; 6]);
}

fn quality<K: Kernel>(delay: usize) {
    let mut i = Interpolator::<K, f64>::new();
    assert_eq!(i.base_latency(), delay);
    let ramp: [f64; 400] = core::array::from_fn(|n| n as f64);
    let mut out = [0.0; 400];
    assert_eq!(i.process(1.0, &ramp, &mut out), 400);
    assert_eq!(out[..delay], vec![0.0; delay]);
    assert_eq!(out[delay..], ramp[..400 - delay]);
    i.reset();
    i.process(0.75, &[1.0; 400], &mut out);
    for x in &out[280..] {
        assert!((x - 1.0).abs() < 1e-12);
    }
    i.reset();
    i.process(0.75, &ramp, &mut out);
    for (n, x) in out.iter().enumerate().skip(280) {
        let t = n as f64 * 0.75 - delay as f64;
        let expected = if delay == 0 { t.floor() } else { t };
        assert!((x - expected).abs() < 1e-10, "at {t} got {x}");
    }
}

#[test]
fn b2_identity_dc_and_ramps() {
    quality::<ZeroOrderHold>(0);
    quality::<Linear>(1);
    quality::<CatmullRom>(2);
    quality::<Lagrange>(2);
    quality::<WindowedSinc>(100);
}

fn packed<K: Kernel>() {
    fn rt<T: RtSafe>() {}
    rt::<Interpolator<K, F32x4>>();
    let mut i = Interpolator::<K, F32x4>::new();
    let input = [F32x4::from_array([1.0, 2.0, -1.0, 0.0]); 256];
    let mut out = [input[0]; 256];
    no_alloc(|| {
        i.process_adding(0.875, &input, &mut out, F32x4::from_array([0.5; 4]));
        i.reset();
        i.process_adding_wrapping(1.0, &input[..1], &mut out, F32x4::from_array([-0.25; 4]));
    });
    let got = out[255].to_array();
    for (x, expected) in got.into_iter().zip([1.25, 2.5, -1.25, 0.0]) {
        assert!((x - expected).abs() < 2e-5);
    }
}

#[test]
fn b5_packed_processing_is_rt_safe() {
    packed::<ZeroOrderHold>();
    packed::<Linear>();
    packed::<CatmullRom>();
    packed::<Lagrange>();
    packed::<WindowedSinc>();
}

#[test]
fn b2_cubic_and_quartic_reproduction() {
    let quadratic = [0.0, 1.0, 4.0, 9.0, 16.0];
    let mut out = [0.0; 10];
    Interpolator::<CatmullRom>::new().process(0.5, &quadratic, &mut out);
    assert_eq!(out[9], 2.5_f32.powi(2));
    let quartic = quadratic.map(|x| x * x);
    Interpolator::<Lagrange>::new().process(0.5, &quartic, &mut out);
    assert_eq!(out[9], 2.5_f32.powi(4));
}

#[test]
fn b2_sinc_preserves_a_fractionally_sampled_tone() {
    let input: [f32; 400] = core::array::from_fn(|n| (n as f64 * 0.7).sin() as f32);
    let mut out = [0.0; 500];
    let mut i = Interpolator::<WindowedSinc>::new();
    i.process(0.75, &input, &mut out);
    for (n, &value) in out.iter().enumerate().skip(280) {
        let expected = ((n as f64 * 0.75 - 100.0) * 0.7).sin();
        assert!((f64::from(value) - expected).abs() < 1e-5);
    }
    i.reset();
    i.process_wrapping(1.0, &[1.0], &mut out);
    i.process_wrapping(1e-45, &[1.0], &mut out[..2]);
    assert_eq!(out[1], 1.0);
}

#[test]
fn b1_invalid_ratios_leave_the_stream_unchanged() {
    let mut i = Interpolator::<Linear>::new();
    let mut out = [9.0; 2];
    for ratio in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(i.process(ratio, &[1.0], &mut out), 0);
        assert_eq!(out, [9.0; 2]);
    }
    i.process(1.0, &[2.0, 3.0], &mut out);
    assert_eq!(out, [0.0, 2.0]);
}

#[test]
fn b1_circular_blocks_resume_across_wraps_and_reset() {
    let ring = [1.0, 2.0, 3.0];
    let mut i = Interpolator::<ZeroOrderHold>::new();
    let mut whole = [0.0; 4];
    assert_eq!(i.process_wrapping(1.0, &ring, &mut whole), 4);
    assert_eq!(whole, [1.0, 2.0, 3.0, 1.0]);
    i.reset();
    let mut split = [0.0; 4];
    assert_eq!(i.process_wrapping(1.0, &ring, &mut split[..2]), 2);
    assert_eq!(i.process_wrapping(1.0, &ring, &mut split[2..]), 2);
    assert_eq!(split, whole);
    i.reset();
    let mut mixed = [1.0; 4];
    for block in mixed.chunks_mut(2) {
        assert_eq!(i.process_adding_wrapping(1.0, &ring, block, 0.5), 2);
    }
    assert_eq!(mixed, whole.map(|x| 1.0 + 0.5 * x));
}

#[test]
fn b1_fractional_reads_match_independent_positions() {
    let input: Vec<_> = (1..=2000).map(|n| n as f32).collect();
    for (num, den) in [(1, 10), (3, 10), (1, 3), (11, 10), (7, 5)] {
        let ratio = num as f64 / den as f64;
        let mut i = Interpolator::<ZeroOrderHold>::new();
        let mut out = [0.0; 1001];
        let mut used = 0;
        for block in out.chunks_mut(11) {
            used += i.process(ratio, &input[used..], block);
        }
        for (n, &x) in out.iter().enumerate() {
            assert_eq!(x, input[n * num / den], "ratio {ratio}, output {n}");
        }
        assert_eq!(used, 1 + (out.len() - 1) * num / den);
    }
}
