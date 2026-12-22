// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.1-11 B5 (Linkwitz-Riley) and B7 for it.

mod common;

use std::f64::consts::{PI, SQRT_2};

use common::{
    SAMPLE_RATES, assert_filter_profile, assert_packs_match, audio_band, db, dtft, noise, run, spec,
};
use proptest::prelude::*;
use syrp_dsp_core::{Complex, DspProcessor};
use syrp_dsp_filters::{LinkwitzRileyFilter, LinkwitzRileyFilterType as Kind};
use syrp_rt::no_alloc;
use syrp_simd::{F32x4, F32x8, F64x4};

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

const KINDS: [Kind; 3] = [Kind::LowPass, Kind::HighPass, Kind::AllPass];

fn crossover(kind: Kind, hz: f64, sample_rate: f64) -> LinkwitzRileyFilter<f64> {
    let mut f = LinkwitzRileyFilter::new();
    f.set_type(kind);
    f.set_cutoff_frequency(hz);
    f.prepare(&spec(sample_rate, 1)).unwrap();
    f
}

fn impulse() -> Vec<f64> {
    let mut h = vec![0.0; 32_768];
    h[0] = 1.0;
    h
}

#[test]
fn b5_linkwitz_riley_responses_are_squared_butterworths() {
    for fs in SAMPLE_RATES {
        for f0 in [80.0, 2_000.0, 15_000.0] {
            for kind in KINDS {
                let mut h = impulse();
                run(&mut crossover(kind, f0, fs), &mut h, 1, 512);
                for f in audio_band() {
                    let s = Complex::new(0.0, (PI * f / fs).tan() / (PI * f0 / fs).tan());
                    let butterworth = (s * s + s * SQRT_2 + 1.0).inv();
                    let (low, high) = (butterworth.powu(2), (s * s * butterworth).powu(2));
                    let expected = match kind {
                        Kind::LowPass => low,
                        Kind::HighPass => high,
                        _ => low + high,
                    };
                    let what = format!("{kind:?} {f} Hz at {fs}");
                    assert_filter_profile(dtft(&h, f, fs), expected, &what);
                }
            }
        }
    }
}

#[test]
fn b5_bands_are_6_db_down_at_the_cutoff_and_sum_to_the_all_pass() {
    let mut split = crossover(Kind::LowPass, 1_000.0, 48_000.0);
    let mut all = crossover(Kind::AllPass, 1_000.0, 48_000.0);
    let x = impulse();
    let bands: Vec<_> = x
        .iter()
        .map(|&x| split.process_sample_bands(0, x))
        .collect();
    let (low, high): (Vec<_>, Vec<_>) = bands.into_iter().unzip();
    for (n, &x) in x.iter().enumerate() {
        let y = all.process_sample(0, x);
        assert!((low[n] + high[n] - y).abs() < 1e-14, "sample {n}");
    }
    let sum: Vec<_> = low.iter().zip(&high).map(|(l, h)| l + h).collect();
    for f in audio_band() {
        assert!(db(dtft(&sum, f, 48_000.0).norm()).abs() < 1e-6, "{f} Hz");
    }
    for band in [low, high] {
        let gain = db(dtft(&band, 1_000.0, 48_000.0).norm());
        assert!((gain - db(0.5)).abs() < 1e-6, "{gain}");
    }
}

proptest! {
    #[test]
    fn b5_linkwitz_riley_modulation_stays_bounded(seed in any::<u64>()) {
        let mut f = LinkwitzRileyFilter::<f32>::new();
        f.prepare(&spec(48_000.0, 1)).unwrap();
        for v in noise::<f32>(seed, 6_000).chunks(2) {
            f.set_cutoff_frequency(12_000.0 * (1.0 + v[1]) + 5.0);
            let (low, high) = f.process_sample_bands(0, v[0]);
            prop_assert!(low.abs() < 1e3 && high.abs() < 1e3, "{} {}", low, high);
        }
    }

    #[test]
    fn b7_linkwitz_riley_lane_packs_equal_scalar(
        hz in 5.0..23_900.0_f32, seed in any::<u64>(), block in 1..200_usize, kind in 0..3_usize,
    ) {
        let mut a = LinkwitzRileyFilter::<f32>::new();
        let mut b = LinkwitzRileyFilter::<F32x4>::new();
        let mut c = LinkwitzRileyFilter::<F32x8>::new();
        a.set_type(KINDS[kind]);
        b.set_type(KINDS[kind]);
        c.set_type(KINDS[kind]);
        a.set_cutoff_frequency(hz);
        b.set_cutoff_frequency(F32x4::from_array([hz; 4]));
        c.set_cutoff_frequency(F32x8::from_array([hz; 8]));
        assert_packs_match(a.clone(), b, seed, block);
        assert_packs_match(a, c, seed, block);
        assert_packs_match(
            LinkwitzRileyFilter::<f64>::new(), LinkwitzRileyFilter::<F64x4>::new(), seed, block,
        );
    }
}

#[test]
fn b7_linkwitz_riley_audio_calls_are_allocation_free() {
    let mut f = LinkwitzRileyFilter::<F32x8>::new();
    f.prepare(&spec(48_000.0, 11)).unwrap();
    let mut data = noise::<f32>(4, 11 * 128);
    let first = data.clone();
    no_alloc(|| {
        run(&mut f, &mut data, 11, 50);
        f.set_type(Kind::HighPass);
        f.set_cutoff_frequency(F32x8::from_array([900.0; 8]));
        f.process_sample(1, F32x8::from_array([0.1; 8]));
        f.snap_to_zero();
        f.reset();
    });
    // A reset filter repeats itself.
    let mut again = first.clone();
    run(&mut f, &mut again, 11, 128);
    f.reset();
    let mut twice = first;
    run(&mut f, &mut twice, 11, 128);
    assert_eq!(again, twice);
}
