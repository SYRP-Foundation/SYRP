// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.1-11 B5 (ladder and ballistics) and B7 for them.

mod common;

use std::f64::consts::{PI, TAU};

use common::{
    SAMPLE_RATES, assert_filter_profile, assert_packs_match, audio_band, db, dtft, noise, run, spec,
};
use proptest::prelude::*;
use syrp_dsp_core::{Complex, DspProcessor};
use syrp_dsp_filters::{
    BallisticsFilter, BallisticsLevelType as Level, LadderFilter, LadderFilterMode as Mode,
};
use syrp_rt::no_alloc;
use syrp_simd::{F32x4, F32x8, F64x4};

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

const MODES: [Mode; 6] = [
    Mode::Lpf12,
    Mode::Hpf12,
    Mode::Bpf12,
    Mode::Lpf24,
    Mode::Hpf24,
    Mode::Bpf24,
];

fn ladder(mode: Mode, hz: f64, resonance: f64, drive: f64, sample_rate: f64) -> LadderFilter<f64> {
    let mut f = LadderFilter::new();
    f.set_mode(mode);
    f.set_cutoff_frequency_hz(hz);
    f.set_resonance(resonance);
    f.set_drive(drive);
    f.prepare(&spec(sample_rate, 1)).unwrap();
    f
}

#[test]
fn b5_quiet_ladder_responses_match_the_analogue_ladder() {
    for fs in SAMPLE_RATES {
        for (f0, resonance) in [(150.0, 0.5), (2_000.0, 0.0), (9_000.0, 0.8)] {
            for mode in MODES {
                // Far below the saturation, where the ladder is linear.
                let quiet = 1e-6;
                let mut h = vec![0.0; 32_768];
                h[0] = quiet;
                run(&mut ladder(mode, f0, resonance, 1.0, fs), &mut h, 1, 512);
                h.iter_mut().for_each(|h| *h /= quiet);
                for f in audio_band() {
                    let s = Complex::new(0.0, (PI * f / fs).tan() / (PI * f0 / fs).tan());
                    let p = s + 1.0;
                    let numerator = match mode {
                        Mode::Lpf12 => p * p,
                        Mode::Hpf12 => s * s * p * p,
                        Mode::Bpf12 => s * p * p * 2.0,
                        Mode::Lpf24 => Complex::new(1.0, 0.0),
                        Mode::Hpf24 => s.powu(4),
                        _ => s * s * 4.0,
                    };
                    let expected = numerator / (p.powu(4) + 4.0 * resonance);
                    let what = format!("{mode:?} {f} Hz, resonance {resonance} at {fs}");
                    assert_filter_profile(dtft(&h, f, fs), expected, &what);
                }
            }
        }
    }
}

/// The amplitudes of harmonics 1 to 3 of a 1 kHz sine of amplitude `a`, in the steady state.
fn harmonics(f: &mut LadderFilter<f64>, a: f64) -> [f64; 3] {
    let sine = |n: usize| a * (TAU * n as f64 / 48.0).sin();
    let y: Vec<f64> = (0..9_600).map(sine).collect();
    let mut y = y;
    run(f, &mut y, 1, 512);
    [1.0, 2.0, 3.0].map(|k| 2.0 * dtft(&y[4_800..], 1_000.0 * k, 48_000.0).norm() / 4_800.0)
}

#[test]
fn b5_drive_saturates_the_input_and_keeps_quiet_gain() {
    // With the cutoff far above, the output is tanh(drive x) / drive.
    let run = |drive, a| harmonics(&mut ladder(Mode::Lpf12, 20_000.0, 0.0, drive, 48_000.0), a);
    let quiet = db(run(8.0, 1e-4)[0] / run(1.0, 1e-4)[0]);
    assert!(quiet.abs() < 0.01, "{quiet} dB");
    for (drive, a) in [(1.0, 0.5), (4.0, 0.5), (1.0, 2.0)] {
        let sum = |k: f64| -> f64 {
            let n = 4_800;
            (0..n)
                .map(|i| TAU * f64::from(i) / f64::from(n))
                .map(|t| (drive * a * t.sin()).tanh() / drive * (k * t).sin())
                .sum::<f64>()
                / f64::from(n / 2)
        };
        let [h1, h2, h3] = run(drive, a);
        assert!(db(h1 / sum(1.0)).abs() < 0.1, "drive {drive}: {h1}");
        assert!(db(h3 / sum(3.0).abs()).abs() < 0.5, "drive {drive}: {h3}");
        assert!(h2 < 1e-6, "drive {drive}: even harmonic {h2}");
    }
}

#[test]
fn b5_ladder_rings_with_resonance_and_dies_without() {
    let tail = |resonance: f64| {
        let mut y = vec![0.0; 48_000];
        y[0] = 0.5;
        run(
            &mut ladder(Mode::Lpf24, 1_000.0, resonance, 1.0, 48_000.0),
            &mut y,
            1,
            512,
        );
        y[24_000..].iter().fold(0.0, |m: f64, y| m.max(y.abs()))
    };
    assert!(tail(0.0) < 1e-12);
    assert!(tail(0.9) < 1e-12);
    // At the edge of oscillation, saturation alone eats the energy, and slowly.
    let edge = tail(1.0);
    assert!((1e-4..0.5).contains(&edge), "{edge}");
}

#[test]
fn b5_ladder_parameters_glide_over_50_ms() {
    let mut f = ladder(Mode::Lpf24, 100.0, 0.0, 1.0, 48_000.0);
    let mut settled = ladder(Mode::Lpf24, 8_000.0, 0.0, 1.0, 48_000.0);
    let mut old = ladder(Mode::Lpf24, 100.0, 0.0, 1.0, 48_000.0);
    f.set_cutoff_frequency_hz(8_000.0);
    let tone = |n: usize| 0.01 * (TAU * n as f64 / 48.0).sin();
    let mut y: Vec<f64> = (0..9_600).map(tone).collect();
    let (mut target, mut before) = (y.clone(), y.clone());
    run(&mut f, &mut y, 1, 512);
    run(&mut settled, &mut target, 1, 512);
    run(&mut old, &mut before, 1, 512);
    let apart = |a: &[f64], b: &[f64]| {
        a.iter()
            .zip(b)
            .fold(0.0, |m: f64, (a, b)| m.max((a - b).abs()))
    };
    assert!(
        apart(&y[..24], &before[..24]) < 1e-4,
        "it starts at the old cutoff"
    );
    assert!(
        apart(&y[600..1_200], &target[600..1_200]) > 1e-3,
        "it is on its way at 25 ms"
    );
    assert!(
        apart(&y[2_600..], &target[2_600..]) < 1e-9,
        "it has arrived after 50 ms"
    );
    // `reset` ends a glide.
    let mut g = ladder(Mode::Lpf24, 100.0, 0.0, 1.0, 48_000.0);
    g.set_cutoff_frequency_hz(8_000.0);
    g.reset();
    let mut z: Vec<f64> = (0..9_600).map(tone).collect();
    run(&mut g, &mut z, 1, 512);
    assert_eq!(z, target);
}

#[test]
fn b5_a_disabled_ladder_passes_audio_through_and_keeps_running() {
    let input = noise::<f64>(5, 256);
    let mut on = ladder(Mode::Bpf24, 900.0, 0.4, 2.0, 48_000.0);
    let mut off = on.clone();
    off.set_enabled(false);
    let (mut a, mut b) = (input.clone(), input.clone());
    run(&mut on, &mut a, 1, 64);
    run(&mut off, &mut b, 1, 64);
    assert_eq!(b, input);
    off.set_enabled(true);
    let (mut a, mut b) = (input.clone(), input);
    run(&mut on, &mut a, 1, 64);
    run(&mut off, &mut b, 1, 64);
    assert_eq!(a, b);
}

fn ballistics(kind: Level, attack: f64, release: f64, sample_rate: f64) -> BallisticsFilter<f64> {
    let mut f = BallisticsFilter::new();
    f.set_level_calculation_type(kind);
    f.set_attack_time(attack);
    f.set_release_time(release);
    f.prepare(&spec(sample_rate, 1)).unwrap();
    f
}

#[test]
fn b5_attack_and_release_are_time_constants() {
    for fs in SAMPLE_RATES {
        for (kind, power) in [(Level::Peak, 1), (Level::Rms, 2)] {
            let mut f = ballistics(kind, 10.0, 50.0, fs);
            let (rise, fall) = ((0.010 * fs).round() as usize, (0.050 * fs).round() as usize);
            let mut level = 0.0;
            for _ in 0..rise {
                level = f.process_sample(0, -0.8);
            }
            // One time constant covers 63.2 % of the step (of the squared step for RMS).
            let expected = 0.8_f64.powi(power) * (1.0 - (-(rise as f64) / (0.010 * fs)).exp());
            assert!(
                (level.powi(power) - expected).abs() < 1e-9,
                "{kind:?} at {fs}"
            );
            f.reset_to(0.8);
            for _ in 0..fall {
                level = f.process_sample(0, 0.0);
            }
            let expected = 0.8_f64.powi(power) * (-(fall as f64) / (0.050 * fs)).exp();
            assert!(
                (level.powi(power) - expected).abs() < 1e-9,
                "{kind:?} at {fs}"
            );
        }
    }
}

#[test]
fn b5_peak_and_rms_levels_of_a_sine() {
    let sine = |n: usize| 0.5 * (TAU * n as f64 / 48.0).sin();
    let mut rms = ballistics(Level::Rms, 100.0, 100.0, 48_000.0);
    let mut peak = ballistics(Level::Peak, 0.0, 1_000.0, 48_000.0);
    let (mut r, mut p) = (0.0, 0.0);
    for n in 0..96_000 {
        r = rms.process_sample(0, sine(n));
        p = peak.process_sample(0, sine(n));
    }
    assert!(db(r / (0.5 / 2.0_f64.sqrt())).abs() < 0.05, "{r}");
    assert!(db(p / 0.5).abs() < 0.05, "{p}");
}

#[test]
fn b5_times_below_a_microsecond_follow_at_once() {
    for ms in [0.0, 0.000_9, -3.0, f64::NAN] {
        let mut f = ballistics(Level::Peak, ms, ms, 48_000.0);
        assert_eq!(
            [0.5, -1.0, 0.25, 0.0].map(|x| f.process_sample(0, x)),
            [0.5, 1.0, 0.25, 0.0]
        );
    }
}

proptest! {
    #[test]
    fn b5_ladder_modulation_stays_bounded(seed in any::<u64>(), mode in 0..6_usize) {
        let mut f = LadderFilter::<f32>::new();
        f.set_mode(MODES[mode]);
        f.prepare(&spec(48_000.0, 1)).unwrap();
        for v in noise::<f32>(seed, 400).chunks(4) {
            f.set_cutoff_frequency_hz(12_000.0 * (1.0 + v[0]) + 5.0);
            f.set_resonance(v[1].abs());
            f.set_drive(1.0 + 20.0 * v[2].abs());
            let mut y = noise::<f32>(seed ^ u64::from(v[3].to_bits()), 64);
            y.iter_mut().for_each(|y| *y *= 100.0);
            run(&mut f, &mut y, 1, 64);
            // Saturated at 1, whatever the input; the high-pass mix adds up to 16 of them.
            prop_assert!(y.iter().all(|y| y.abs() <= 16.5), "{:?}", y);
        }
    }

    #[test]
    fn b7_ladder_and_ballistics_lane_packs_equal_scalar(
        hz in 5.0..23_900.0_f32, resonance in 0.0..1.0_f32, drive in 1.0..30.0_f32,
        attack in 0.0..50.0_f32, rms in any::<bool>(),
        seed in any::<u64>(), block in 1..200_usize, mode in 0..6_usize,
    ) {
        let mut a = LadderFilter::<f32>::new();
        let mut b = LadderFilter::<F32x4>::new();
        let mut c = LadderFilter::<F32x8>::new();
        a.set_mode(MODES[mode]);
        b.set_mode(MODES[mode]);
        c.set_mode(MODES[mode]);
        a.set_cutoff_frequency_hz(hz);
        b.set_cutoff_frequency_hz(F32x4::from_array([hz; 4]));
        c.set_cutoff_frequency_hz(F32x8::from_array([hz; 8]));
        a.set_resonance(resonance);
        b.set_resonance(F32x4::from_array([resonance; 4]));
        c.set_resonance(F32x8::from_array([resonance; 8]));
        a.set_drive(drive);
        b.set_drive(F32x4::from_array([drive; 4]));
        c.set_drive(F32x8::from_array([drive; 8]));
        assert_packs_match(a.clone(), b, seed, block);
        assert_packs_match(a, c, seed, block);
        assert_packs_match(LadderFilter::<f64>::new(), LadderFilter::<F64x4>::new(), seed, block);

        let kind = if rms { Level::Rms } else { Level::Peak };
        let mut a = BallisticsFilter::<f32>::new();
        let mut b = BallisticsFilter::<F32x8>::new();
        a.set_level_calculation_type(kind);
        b.set_level_calculation_type(kind);
        a.set_attack_time(attack);
        b.set_attack_time(F32x8::from_array([attack; 8]));
        assert_packs_match(a, b, seed, block);
        assert_packs_match(
            BallisticsFilter::<f64>::new(), BallisticsFilter::<F64x4>::new(), seed, block,
        );
    }
}

#[test]
fn b7_ladder_and_ballistics_audio_calls_are_allocation_free() {
    let mut f = LadderFilter::<F32x8>::new();
    let mut b = BallisticsFilter::<F32x8>::new();
    f.prepare(&spec(48_000.0, 11)).unwrap();
    b.prepare(&spec(48_000.0, 11)).unwrap();
    let mut data = noise::<f32>(4, 11 * 128);
    let x = F32x8::from_array([0.5; 8]);
    no_alloc(|| {
        run(&mut f, &mut data, 11, 50);
        run(&mut b, &mut data, 11, 50);
        f.set_mode(Mode::Hpf24);
        f.set_cutoff_frequency_hz(x);
        f.set_resonance(x);
        f.set_drive(x);
        f.set_enabled(false);
        f.reset();
        b.set_level_calculation_type(Level::Rms);
        b.set_attack_time(x);
        b.set_release_time(x);
        b.process_sample(1, x);
        b.snap_to_zero();
        b.reset_to(x);
        b.reset();
    });
    assert!(data.iter().all(|x| x.is_finite()));
}
