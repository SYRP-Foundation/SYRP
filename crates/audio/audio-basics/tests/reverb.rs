// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.1-16 B4 and B5: the reverb. The expected responses are computed from Freeverb's
//! published structure (comb and allpass transfer functions), not from this crate's code.

use core::f64::consts::PI;

use proptest::prelude::*;
use syrp_audio_basics::reverb::{Parameters, Reverb, ReverbError};
use syrp_error::Diagnostic;
use syrp_rt::{GuardedAllocator, RtSafe, no_alloc};

#[global_allocator]
static ALLOC: GuardedAllocator = GuardedAllocator;

const COMBS: [f64; 8] = [
    1116.0, 1188.0, 1277.0, 1356.0, 1422.0, 1491.0, 1557.0, 1617.0,
];
const ALLPASSES: [f64; 4] = [556.0, 441.0, 341.0, 225.0];

type C = (f64, f64);
fn mul(a: C, b: C) -> C {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}
fn div(a: C, b: C) -> C {
    let n = b.0 * b.0 + b.1 * b.1;
    mul(a, (b.0 / n, -b.1 / n))
}

/// Only the reverberated signal, at unity wet gain.
fn wet_only() -> Parameters {
    Parameters::default()
        .with_wet_level(1.0 / 3.0)
        .with_dry_level(0.0)
}

fn reverb(rate: f64, p: Parameters) -> Reverb {
    let mut r = Reverb::new(rate).unwrap();
    r.set_parameters(p);
    r.reset();
    r
}

fn impulse_response(rate: f64, p: Parameters, frames: usize) -> [Vec<f32>; 2] {
    let (mut l, mut r) = (vec![0.0; frames], vec![0.0; frames]);
    l[0] = 1.0;
    reverb(rate, p).process_stereo(&mut l, &mut r);
    [l, r]
}

/// Freeverb's transfer function at `w` radians per sample, for one side.
fn transfer(rate: f64, p: &Parameters, spread: f64, w: f64) -> C {
    let feedback = f64::from(p.room_size()) * 0.28 + 0.7;
    let damp = f64::from(p.damping()) * 0.4;
    let delay = |d: f64| {
        let n = ((d + spread) * rate / 44_100.0).round();
        ((w * n).cos(), -(w * n).sin())
    };
    let low_pass = div((1.0 - damp, 0.0), (1.0 - damp * w.cos(), damp * w.sin()));
    let mut sum = (0.0, 0.0);
    for d in COMBS {
        let z = delay(d);
        let loop_gain = mul(z, (low_pass.0 * feedback, low_pass.1 * feedback));
        let comb = div(z, (1.0 - loop_gain.0, -loop_gain.1));
        sum = (sum.0 + comb.0, sum.1 + comb.1);
    }
    for d in ALLPASSES {
        let z = delay(d);
        let section = div((1.5 * z.0 - 1.0, 1.5 * z.1), (1.0 - 0.5 * z.0, -0.5 * z.1));
        sum = mul(sum, section);
    }
    (sum.0 * 0.015, sum.1 * 0.015)
}

/// An in-place radix-2 Fourier transform.
fn fft(data: &mut [C]) {
    let n = data.len();
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if i < j {
            data.swap(i, j);
        }
    }
    let mut half = 1;
    while half < n {
        let step = -PI / half as f64;
        let turns: Vec<C> = (0..half)
            .map(|k| ((step * k as f64).cos(), (step * k as f64).sin()))
            .collect();
        for group in data.chunks_exact_mut(half * 2) {
            let (a, b) = group.split_at_mut(half);
            for ((x, y), t) in a.iter_mut().zip(b).zip(&turns) {
                let v = mul(*y, *t);
                *y = (x.0 - v.0, x.1 - v.1);
                *x = (x.0 + v.0, x.1 + v.1);
            }
        }
        half *= 2;
    }
}

#[test]
fn b4_spectral_envelope_matches_freeverb_in_third_octaves() {
    let n = 1 << 17;
    for (rate, room, damping) in [
        (44_100.0, 0.5, 0.5),
        (48_000.0, 0.2, 1.0),
        (96_000.0, 0.3, 0.0),
    ] {
        let p = wet_only().with_room_size(room).with_damping(damping);
        for (spread, response) in [0.0, 23.0].into_iter().zip(impulse_response(rate, p, n)) {
            let mut spectrum: Vec<C> = response.iter().map(|&x| (f64::from(x), 0.0)).collect();
            fft(&mut spectrum);
            for band in 0..27 {
                let centre = 50.0 * 2.0_f64.powf(f64::from(band) / 3.0);
                let edge = 2.0_f64.powf(1.0 / 6.0);
                let bin = |f: f64| (f * n as f64 / rate) as usize;
                let (mut got, mut want) = (0.0, 0.0);
                for (k, x) in spectrum
                    .iter()
                    .enumerate()
                    .take(bin(centre * edge).min(n / 2))
                    .skip(bin(centre / edge))
                {
                    let h = transfer(rate, &p, spread, 2.0 * PI * k as f64 / n as f64);
                    got += x.0 * x.0 + x.1 * x.1;
                    want += h.0 * h.0 + h.1 * h.1;
                }
                let db = 10.0 * (got / want).log10();
                assert!(db.abs() < 0.5, "{rate} {room} {centre}: {db} dB");
            }
        }
    }
}

/// RT60 in seconds from Schroeder's backward integral: twice the -5 dB to -35 dB time.
fn rt60(rate: f64, energy: &[f64]) -> f64 {
    let mut tail: Vec<f64> = energy.to_vec();
    for i in (0..tail.len() - 1).rev() {
        tail[i] += tail[i + 1];
    }
    let at = |db: f64| {
        let level = tail[0] * 10.0_f64.powf(db / 10.0);
        tail.iter().position(|&x| x < level).unwrap() as f64
    };
    2.0 * (at(-35.0) - at(-5.0)) / rate
}

#[test]
fn b4_rt60_follows_the_comb_decay_at_every_sample_rate() {
    for room in [0.0_f32, 0.5, 0.8] {
        for rate in [44_100.0, 48_000.0, 96_000.0] {
            let feedback = f64::from(room) * 0.28 + 0.7;
            // Undamped, a comb of `d` samples falls by `feedback` every `d` samples.
            let slowest = 3.0 * (1617.0 / 44_100.0) / -feedback.log10();
            let frames = (rate * slowest * 1.5) as usize;
            let p = wet_only().with_room_size(room).with_damping(0.0);
            let [left, _] = impulse_response(rate, p, frames);
            let energy: Vec<f64> = left.iter().map(|&x| f64::from(x).powi(2)).collect();
            let mut model = vec![0.0; frames];
            for d in COMBS {
                let samples = d * rate / 44_100.0;
                for (i, e) in model.iter_mut().enumerate() {
                    *e += feedback.powf(2.0 * i as f64 / samples) / samples;
                }
            }
            let (got, want) = (rt60(rate, &energy), rt60(rate, &model));
            assert!(
                (got / want - 1.0).abs() < 0.05,
                "{room} {rate}: {got} {want}"
            );
        }
    }
}

#[test]
fn b4_damping_shortens_the_high_frequency_tail() {
    let highs = |damping| {
        let p = wet_only().with_damping(damping);
        let [l, _] = impulse_response(48_000.0, p, 48_000);
        // A first difference weights the top of the spectrum.
        l[24_000..]
            .windows(2)
            .map(|w| (w[1] - w[0]).powi(2))
            .sum::<f32>()
    };
    let (none, half, full) = (highs(0.0), highs(0.5), highs(1.0));
    assert!(
        none > 10.0 * half && half > 2.0 * full,
        "{none} {half} {full}"
    );
}

#[test]
fn b4_parameters_have_the_documented_defaults_and_ranges() {
    let p = Reverb::new(48_000.0).unwrap().parameters();
    let read = |p: Parameters| {
        [
            p.room_size(),
            p.damping(),
            p.wet_level(),
            p.dry_level(),
            p.width(),
            p.freeze_mode(),
        ]
    };
    assert_eq!(read(p), [0.5, 0.5, 0.33, 0.4, 1.0, 0.0]);
    let all = |x| {
        Parameters::default()
            .with_room_size(x)
            .with_damping(x)
            .with_wet_level(x)
            .with_dry_level(x)
            .with_width(x)
            .with_freeze_mode(x)
    };
    for (given, kept) in [(-1.0, 0.0), (0.25, 0.25), (2.0, 1.0), (f32::NAN, 0.0)] {
        assert_eq!(read(all(given)), [kept; 6]);
    }
    assert!(!p.with_freeze_mode(0.49).is_frozen());
    assert!(p.with_freeze_mode(0.51).is_frozen());
}

fn noise(n: usize, mut seed: u32) -> Vec<f32> {
    (0..n)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (f64::from(seed) / f64::from(u32::MAX) - 0.5) as f32
        })
        .collect()
}

#[test]
fn b4_dry_and_width_mix_as_freeverb() {
    // Dry only: twice the level, and no reverberation.
    let p = Parameters::default()
        .with_wet_level(0.0)
        .with_dry_level(0.25);
    let (l0, r0) = (noise(4000, 1), noise(4000, 2));
    let (mut l, mut r) = (l0.clone(), r0.clone());
    reverb(48_000.0, p).process_stereo(&mut l, &mut r);
    assert!(
        l.iter()
            .zip(&l0)
            .chain(r.iter().zip(&r0))
            .all(|(y, x)| *y == x * 0.5)
    );

    let wet = |width| impulse_response(48_000.0, wet_only().with_width(width), 9600);
    let ([a, b], [c, d], [m, n]) = (wet(1.0), wet(0.5), wet(0.0));
    assert_eq!(m, n);
    assert_ne!(a, b);
    for i in 0..a.len() {
        assert!((c[i] - (0.75 * a[i] + 0.25 * b[i])).abs() < 1e-7);
        assert!((d[i] - (0.75 * b[i] + 0.25 * a[i])).abs() < 1e-7);
        assert!((m[i] - 0.5 * (a[i] + b[i])).abs() < 1e-7);
    }
}

#[test]
fn b4_mono_is_the_left_side_of_a_wide_centred_stereo_signal() {
    let input = noise(9600, 7);
    let (mut l, mut r, mut m) = (input.clone(), input.clone(), input);
    let p = Parameters::default();
    reverb(48_000.0, p).process_stereo(&mut l, &mut r);
    reverb(48_000.0, p.with_width(0.3)).process_mono(&mut m);
    for (a, b) in l.iter().zip(m) {
        assert!((a - b).abs() < 1e-6);
    }
}

#[test]
fn b4_freeze_holds_the_tail_and_ignores_input() {
    let mut r = reverb(48_000.0, wet_only());
    let (mut a, mut b) = (noise(24_000, 3), noise(24_000, 4));
    r.process_stereo(&mut a, &mut b);
    r.set_parameters(wet_only().with_freeze_mode(1.0));
    let power = |r: &mut Reverb, level: f32| {
        let mut l: Vec<f32> = noise(48_000, 5).iter().map(|x| x * level).collect();
        let mut q = l.clone();
        r.process_stereo(&mut l, &mut q);
        l.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>()
    };
    power(&mut r, 0.0); // past the ramp, and the allpasses settle
    let start = power(&mut r, 0.0);
    assert!(start > 1e-3, "{start}");
    for _ in 0..8 {
        power(&mut r, 1.0);
    }
    let end = power(&mut r, 0.0);
    assert!((end / start - 1.0).abs() < 0.1, "{start} {end}");
    // Unfreezing lets it decay again.
    r.set_parameters(wet_only());
    for _ in 0..3 {
        power(&mut r, 0.0);
    }
    assert!(power(&mut r, 0.0) < start * 1e-6);
}

#[test]
fn b4_parameter_changes_do_not_click() {
    // A slow sine moves little per sample, so a jump in any gain would stand out.
    let sine: Vec<f32> = (0..96_000)
        .map(|i| (2.0 * PI * 50.0 * f64::from(i) / 48_000.0).sin() as f32)
        .collect();
    let largest_step = |after: Parameters| {
        let mut r = reverb(48_000.0, Parameters::default());
        let (mut a, mut b) = (sine.clone(), sine.clone());
        // Change at a peak of the sine, where its own slope is smallest.
        let at = 48_240;
        r.process_stereo(&mut a[..at], &mut b[..at]);
        r.set_parameters(after);
        r.process_stereo(&mut a[at..], &mut b[at..]);
        a[at - 1..at + 480]
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max)
    };
    let steady = largest_step(Parameters::default());
    let p = Parameters::default();
    for after in [
        p.with_dry_level(0.0),
        p.with_dry_level(1.0),
        p.with_wet_level(0.0),
        p.with_wet_level(1.0),
        p.with_width(0.0),
        p.with_room_size(1.0),
        p.with_damping(1.0),
        p.with_freeze_mode(1.0),
    ] {
        let step = largest_step(after);
        assert!(step < steady * 3.0 + 0.01, "{after:?}: {step} {steady}");
    }
}

#[test]
fn b4_sample_rates_reset_and_errors() {
    let mut r = reverb(44_100.0, wet_only());
    let run = |r: &mut Reverb| {
        let (mut a, mut b) = (noise(5000, 9), noise(5000, 10));
        r.process_stereo(&mut a, &mut b);
        [a, b]
    };
    let first = run(&mut r);
    assert_ne!(run(&mut r), first);
    r.reset();
    assert_eq!(run(&mut r), first);
    for (bad, err, code) in [
        (0.0, ReverbError::InvalidSampleRate, "SYRP-AUDIO-0003"),
        (-1.0, ReverbError::InvalidSampleRate, "SYRP-AUDIO-0003"),
        (f64::NAN, ReverbError::InvalidSampleRate, "SYRP-AUDIO-0003"),
        (
            f64::INFINITY,
            ReverbError::InvalidSampleRate,
            "SYRP-AUDIO-0003",
        ),
        (1e18, ReverbError::TooLarge, "SYRP-AUDIO-0015"),
        (1e300, ReverbError::TooLarge, "SYRP-AUDIO-0015"),
    ] {
        r.reset();
        assert_eq!(r.set_sample_rate(bad), Err(err));
        assert_eq!(err.code().as_str(), code);
        assert!(include_str!("../../../../errors/audio.toml").contains(code));
        assert_eq!(r.sample_rate(), 44_100.0);
        assert_eq!(run(&mut r), first); // unchanged
    }
    r.set_sample_rate(48_000.0).unwrap();
    assert_eq!(r.parameters(), wet_only());
    assert_eq!(run(&mut r), run(&mut reverb(48_000.0, wet_only())));
    // Every delay is at least one sample, even at an absurdly low rate.
    let [a, _] = run(&mut reverb(1.0, wet_only()));
    assert!(a.iter().all(|x| x.is_finite()));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]
    #[test]
    fn b4_block_sizes_do_not_change_the_output(
        sizes in prop::collection::vec(0..400_usize, 1..12),
        rate in 100.0..50_000.0_f64,
    ) {
        let total: usize = sizes.iter().sum();
        let (mut l, mut r) = (noise(total, 11), noise(total, 12));
        let (mut a, mut b) = (l.clone(), r.clone());
        let start = || {
            let mut reverb = Reverb::new(rate).unwrap();
            reverb.set_parameters(wet_only()); // ramps across the blocks
            reverb
        };
        start().process_stereo(&mut l, &mut r);
        let mut reverb = start();
        let mut at = 0;
        for size in sizes {
            reverb.process_stereo(&mut a[at..at + size], &mut b[at..at + size]);
            at += size;
        }
        prop_assert_eq!((a, b), (l, r));
    }
}

#[test]
fn b4_unequal_channels_process_the_common_length() {
    let (mut l, mut r) = ([1.0; 100], [1.0; 40]);
    reverb(48_000.0, Parameters::default()).process_stereo(&mut l, &mut r);
    assert!(l[..40].iter().chain(&r).all(|&x| x != 1.0));
    assert_eq!(l[40..], [1.0; 60]);
}

#[test]
fn b5_reverb_is_rt_safe_and_allocation_free() {
    fn rt<T: RtSafe>() {}
    rt::<Reverb>();
    rt::<Parameters>();
    let mut r = Reverb::new(48_000.0).unwrap();
    let (mut a, mut b) = ([0.5; 1000], [0.25; 1000]);
    no_alloc(|| {
        r.set_parameters(
            Parameters::default()
                .with_room_size(0.9)
                .with_freeze_mode(1.0),
        );
        r.process_stereo(&mut a, &mut b);
        r.process_mono(&mut a);
        r.reset();
        r.process_stereo(&mut a, &mut b);
    });
}
