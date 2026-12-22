// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.1-16 B3 and B5: IIR designs and the filter.

use core::f64::consts::PI;

use proptest::prelude::*;
use syrp_audio_basics::control::ControlSample;
use syrp_audio_basics::iir::{DEFAULT_Q, IirCoefficients, IirError, IirFilter};
use syrp_error::Diagnostic;
use syrp_rt::{Collector, GuardedAllocator, RtHandoff, RtSafe, no_alloc};
use syrp_simd::{F32x4, F64x2};

#[global_allocator]
static ALLOC: GuardedAllocator = GuardedAllocator;

/// A complex number.
type C = (f64, f64);
fn mul(a: C, b: C) -> C {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}
fn div(a: C, b: C) -> C {
    let n = b.0 * b.0 + b.1 * b.1;
    mul(a, (b.0 / n, -b.1 / n))
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    LowPass,
    HighPass,
    BandPass,
    Notch,
    AllPass,
    LowShelf,
    HighShelf,
    Peak,
}
use Kind::*;
const KINDS: [Kind; 8] = [
    LowPass, HighPass, BandPass, Notch, AllPass, LowShelf, HighShelf, Peak,
];
const RATES: [f64; 3] = [44_100.0, 48_000.0, 96_000.0];

fn design(kind: Kind, rate: f64, f: f64, q: f64, gain: f64) -> IirCoefficients {
    match kind {
        LowPass => IirCoefficients::make_low_pass_q(rate, f, q),
        HighPass => IirCoefficients::make_high_pass_q(rate, f, q),
        BandPass => IirCoefficients::make_band_pass_q(rate, f, q),
        Notch => IirCoefficients::make_notch_filter_q(rate, f, q),
        AllPass => IirCoefficients::make_all_pass_q(rate, f, q),
        LowShelf => IirCoefficients::make_low_shelf(rate, f, q, gain),
        HighShelf => IirCoefficients::make_high_shelf(rate, f, q, gain),
        Peak => IirCoefficients::make_peak_filter(rate, f, q, gain),
    }
    .unwrap()
}

/// The cookbook's analogue prototypes at `s = j tan(w/2) / tan(w0/2)`, which the bilinear
/// transform maps to the digital response. Independent of the coefficient formulas.
fn analytic(kind: Kind, rate: f64, f0: f64, q: f64, gain: f64, f: f64) -> C {
    let u = (PI * f / rate).tan() / (PI * f0 / rate).tan();
    let quad = |c2: f64, c1: f64, c0: f64| (c0 - c2 * u * u, c1 * u);
    let a = gain.sqrt();
    let r = a.sqrt() / q;
    let (zeros, poles) = match kind {
        LowPass => ((0.0, 0.0, 1.0), (1.0, 1.0 / q, 1.0)),
        HighPass => ((1.0, 0.0, 0.0), (1.0, 1.0 / q, 1.0)),
        BandPass => ((0.0, 1.0 / q, 0.0), (1.0, 1.0 / q, 1.0)),
        Notch => ((1.0, 0.0, 1.0), (1.0, 1.0 / q, 1.0)),
        AllPass => ((1.0, -1.0 / q, 1.0), (1.0, 1.0 / q, 1.0)),
        LowShelf => ((a, a * r, a * a), (a, r, 1.0)),
        HighShelf => ((a * a, a * r, a), (1.0, r, a)),
        Peak => ((1.0, a / q, 1.0), (1.0, 1.0 / (a * q), 1.0)),
    };
    div(
        quad(zeros.0, zeros.1, zeros.2),
        quad(poles.0, poles.1, poles.2),
    )
}

fn digital(c: &IirCoefficients, rate: f64, f: f64) -> C {
    let [b0, b1, b2, a1, a2] = c.to_array();
    let w = 2.0 * PI * f / rate;
    let (re, im) = ((w.cos(), (2.0 * w).cos()), (-w.sin(), -(2.0 * w).sin()));
    let poly = |c0, c1, c2| (c0 + c1 * re.0 + c2 * re.1, c1 * im.0 + c2 * im.1);
    div(poly(b0, b1, b2), poly(1.0, a1, a2))
}

/// The `filter` tolerance profile: 0.01 dB and 0.1 degrees. Below -100 dB (notch centres and
/// deep stop bands) the absolute difference must be below -100 dB instead.
fn assert_close(got: C, want: C, what: &str) {
    let (g, w) = (got.0.hypot(got.1), want.0.hypot(want.1));
    if w < 1e-5 {
        assert!((got.0 - want.0).hypot(got.1 - want.1) < 1e-5, "{what}");
        return;
    }
    let db = 20.0 * (g / w).log10();
    let ratio = div(got, want);
    let degrees = ratio.1.atan2(ratio.0).to_degrees();
    assert!(
        db.abs() < 0.01 && degrees.abs() < 0.1,
        "{what}: {db} dB, {degrees} deg"
    );
}

/// 20 Hz to 20 kHz in third-octave steps.
fn audible() -> impl Iterator<Item = f64> {
    (0..=30).map(|i| (20.0 * 2.0_f64.powf(f64::from(i) / 3.0)).min(20_000.0))
}

#[test]
fn b3_designs_match_the_analytic_cookbook_response() {
    for kind in KINDS {
        for rate in RATES {
            for (f0, q, gain) in [
                (20.0, DEFAULT_Q, 4.0),
                (80.0, 0.5, 0.1),
                (1_000.0, DEFAULT_Q, 2.0),
                (3_000.0, 12.0, 0.25),
                (19_000.0, 1.0, 8.0),
            ] {
                let c = design(kind, rate, f0, q, gain);
                for f in audible() {
                    let want = analytic(kind, rate, f0, q, gain, f);
                    let what = format!("{kind:?} {rate} {f0} {q} {gain} at {f}");
                    assert_close(digital(&c, rate, f), want, &what);
                }
            }
        }
    }
}

/// Measures the running filter's response at each frequency from its impulse response.
fn measured<S: ControlSample<Element = E>, E: Copy + From<f32>>(
    c: IirCoefficients,
    rate: f64,
    freqs: &[f64],
    lane0: impl Fn(S) -> f64,
) -> Vec<C> {
    let mut filter = IirFilter::<S>::new();
    filter.set_coefficients(c);
    let mut block = vec![S::zero(); (rate * 0.5) as usize];
    block[0] = S::one();
    filter.process_samples(&mut block);
    freqs
        .iter()
        .map(|f| {
            let w = 2.0 * PI * f / rate;
            let (step, mut turn) = ((w.cos(), -w.sin()), (1.0, 0.0));
            block.iter().fold((0.0, 0.0), |sum: C, &x| {
                let sum = (sum.0 + lane0(x) * turn.0, sum.1 + lane0(x) * turn.1);
                turn = mul(turn, step);
                sum
            })
        })
        .collect()
}

#[test]
fn b3_running_filter_matches_the_analytic_response() {
    let freqs = [20.0, 63.0, 250.0, 1_000.0, 4_000.0, 20_000.0];
    for kind in KINDS {
        for rate in RATES {
            for (f0, gain) in [(30.0, 0.5), (1_500.0, 3.0), (18_000.0, 2.0)] {
                let c = design(kind, rate, f0, DEFAULT_Q, gain);
                let single = measured::<f32, _>(c, rate, &freqs, f64::from);
                let double = measured::<f64, _>(c, rate, &freqs, |x| x);
                for ((f, s), d) in freqs.iter().zip(single).zip(double) {
                    let want = analytic(kind, rate, f0, DEFAULT_Q, gain, *f);
                    assert_close(s, want, &format!("f32 {kind:?} {rate} {f0} at {f}"));
                    assert_close(d, want, &format!("f64 {kind:?} {rate} {f0} at {f}"));
                }
            }
        }
    }
}

/// The textbook transposed direct form II in `f64`.
#[derive(Default)]
struct Reference([f64; 2]);
impl Reference {
    fn tick(&mut self, c: &IirCoefficients, x: f64) -> f64 {
        let [b0, b1, b2, a1, a2] = c.to_array();
        let y = b0 * x + self.0[0];
        self.0 = [b1 * x - a1 * y + self.0[1], b2 * x - a2 * y];
        y
    }
}

/// A deterministic test signal in -1..1.
fn noise(n: usize) -> impl Iterator<Item = f32> {
    let mut state = 0x1234_5678_u32;
    (0..n).map(move |_| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        (f64::from(state) / f64::from(u32::MAX) * 2.0 - 1.0) as f32
    })
}

#[test]
fn b3_stepped_coefficients_track_the_reference_for_a_second() {
    for rate in RATES {
        let mut filter = IirFilter::<f32>::new();
        let mut reference = Reference::default();
        let input: Vec<f32> = noise(rate as usize).map(|x| x * 0.25).collect();
        let mut worst = 0.0_f64;
        for (i, block) in input.chunks(480).enumerate() {
            let f = 100.0 * 1.04_f64.powi(i as i32 % 120);
            let c = design(KINDS[i % 8], rate, f, DEFAULT_Q, 1.5);
            filter.set_coefficients(c);
            let mut out = block.to_vec();
            filter.process_samples(&mut out);
            for (x, y) in block.iter().zip(out) {
                let want = reference.tick(&c, f64::from(*x));
                worst = worst.max((f64::from(y) - want).abs());
            }
        }
        assert!(worst <= 1e-5, "{rate}: {worst}");
    }
}

#[test]
fn b3_very_low_and_very_high_cutoffs_stay_stable_in_f32() {
    // Poles near z = -1 lose precision in `f32` (as in the plain form) but stay stable.
    let cases = [
        (192_000.0, 1.0, 1e-3),
        (48_000.0, 2.0, 1e-3),
        (48_000.0, 23_990.0, 2e-2),
    ];
    for (rate, f, tolerance) in cases {
        let c = IirCoefficients::make_high_pass(rate, f).unwrap();
        let mut filter = IirFilter::<f32>::new();
        filter.set_coefficients(c);
        let mut reference = Reference::default();
        for (i, x) in noise(400_000).enumerate() {
            // A DC offset, which these filters exist to remove.
            let x = 0.5 + 0.25 * x;
            let y = f64::from(filter.process_single_sample_raw(x));
            let want = reference.tick(&c, f64::from(x));
            assert!(
                (y - want).abs() < tolerance,
                "{rate} {f} at {i}: {y} {want}"
            );
        }
    }
}

#[test]
fn b3_default_q_is_butterworth_and_gain_is_linear() {
    let r = 48_000.0;
    let q = 0.5_f64.sqrt();
    assert!((DEFAULT_Q - q).abs() < 1e-15);
    let plain = [
        IirCoefficients::make_low_pass(r, 900.0),
        IirCoefficients::make_high_pass(r, 900.0),
        IirCoefficients::make_band_pass(r, 900.0),
        IirCoefficients::make_notch_filter(r, 900.0),
        IirCoefficients::make_all_pass(r, 900.0),
    ];
    for (kind, c) in KINDS.into_iter().zip(plain) {
        assert_eq!(c, Ok(design(kind, r, 900.0, DEFAULT_Q, 1.0)));
    }
    let at = |c: IirCoefficients, f| {
        let h = digital(&c, r, f);
        h.0.hypot(h.1)
    };
    let near = |got: f64, want: f64| assert!((got - want).abs() < 1e-6, "{got} {want}");
    near(at(design(LowPass, r, 900.0, DEFAULT_Q, 0.0), 900.0), q);
    for gain in [0.25, 3.0] {
        near(at(design(Peak, r, 900.0, 2.0, gain), 900.0), gain);
        near(at(design(LowShelf, r, 900.0, DEFAULT_Q, gain), 1e-3), gain);
        near(
            at(design(HighShelf, r, 900.0, DEFAULT_Q, gain), 24_000.0),
            gain,
        );
        near(
            at(design(LowShelf, r, 900.0, DEFAULT_Q, gain), 900.0),
            gain.sqrt(),
        );
    }
}

#[test]
fn b3_invalid_designs_are_coded_errors() {
    let low = IirCoefficients::make_low_pass_q;
    let peak = IirCoefficients::make_peak_filter;
    let raw = IirCoefficients::from_raw;
    for (rate, f) in [
        (0.0, 100.0),
        (-48e3, 100.0),
        (f64::NAN, 100.0),
        (f64::INFINITY, 100.0),
        (48e3, 0.0),
        (48e3, -1.0),
        (48e3, 24e3),
        (48e3, f64::NAN),
    ] {
        assert_eq!(low(rate, f, 1.0), Err(IirError::InvalidFrequency));
    }
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(low(48e3, 100.0, bad), Err(IirError::InvalidQ));
        assert_eq!(peak(48e3, 100.0, 1.0, bad), Err(IirError::InvalidGain));
        for shelf in [
            IirCoefficients::make_low_shelf,
            IirCoefficients::make_high_shelf,
        ] {
            assert_eq!(shelf(48e3, 100.0, 1.0, bad), Err(IirError::InvalidGain));
        }
    }
    let not_representable = Err(IirError::NotRepresentable);
    assert_eq!(raw([1.0; 3], [0.0, 1.0, 1.0]), not_representable);
    assert_eq!(raw([1.0; 3], [f64::INFINITY, 1.0, 1.0]), not_representable);
    assert_eq!(
        raw([f64::NAN, 0.0, 0.0], [1.0, 0.0, 0.0]),
        not_representable
    );
    assert_eq!(raw([1e39, 0.0, 0.0], [1.0, 0.0, 0.0]), not_representable);
    assert_eq!(peak(48e3, 100.0, 0.01, 1e300), not_representable);
    let codes = [
        (IirError::InvalidFrequency, "SYRP-AUDIO-0011"),
        (IirError::InvalidQ, "SYRP-AUDIO-0012"),
        (IirError::InvalidGain, "SYRP-AUDIO-0013"),
        (IirError::NotRepresentable, "SYRP-AUDIO-0014"),
    ];
    let catalogue = include_str!("../../../../errors/audio.toml");
    for (err, code) in codes {
        assert_eq!(err.code().as_str(), code);
        assert!(catalogue.contains(code) && !err.to_string().is_empty());
    }
}

#[test]
fn b3_inactive_reset_and_null_coefficients() {
    let input: Vec<f32> = noise(500).collect();
    let mut filter = IirFilter::<f32>::default();
    let run = |filter: &mut IirFilter<f32>| {
        let mut out = input.clone();
        filter.process_samples(&mut out);
        out
    };
    assert_eq!(run(&mut filter), input);
    for &x in &input {
        assert_eq!(filter.process_single_sample_raw(x), x);
    }
    let c = IirCoefficients::make_low_pass(48_000.0, 300.0).unwrap();
    filter.set_coefficients(c);
    let first = run(&mut filter);
    assert_ne!(first, input);
    assert_ne!(run(&mut filter), first); // the state carries over
    filter.reset();
    assert_eq!(filter.coefficients(), Some(c));
    assert_eq!(run(&mut filter), first);
    filter.make_inactive();
    assert_eq!(filter.coefficients(), None);
    assert_eq!(run(&mut filter), input);
    filter.set_coefficients(c);
    assert_eq!(run(&mut filter), first); // no stale state
    filter.make_inactive();
    filter.set_coefficients(IirCoefficients::default());
    assert_eq!(run(&mut filter), [0.0; 500]);
}

proptest! {
    #[test]
    fn b3_blocks_single_samples_and_lanes_agree(
        kind in 0..8_usize,
        f in 20.0..20_000.0_f64,
        q in 0.3..10.0_f64,
        gain in 0.1..8.0_f64,
        cut in 0..256_usize,
    ) {
        let c = design(KINDS[kind], 48_000.0, f, q, gain);
        let input: Vec<f32> = noise(256).collect();
        let mut whole = input.clone();
        let mut filter = IirFilter::<f32>::new();
        filter.set_coefficients(c);
        let mut split = filter;
        let mut single = filter;
        filter.process_samples(&mut whole);

        let mut parts = input.clone();
        let (a, b) = parts.split_at_mut(cut);
        split.process_samples(a);
        split.process_samples(b);
        prop_assert_eq!(&parts, &whole);

        let mut pack = IirFilter::<F32x4>::new();
        pack.set_coefficients(c);
        for (&x, &y) in input.iter().zip(&whole) {
            prop_assert_eq!(single.process_single_sample_raw(x), y);
            let lanes = pack.process_single_sample_raw(F32x4::from_array([x, 0.0, -x, x]));
            prop_assert_eq!(lanes.to_array(), [y, 0.0, -y, y]);
        }
    }
}

#[test]
fn b3_coefficients_reach_the_audio_thread_through_a_handoff() {
    let mut collector = Collector::new();
    let first = IirCoefficients::make_low_pass(48_000.0, 500.0).unwrap();
    let second = IirCoefficients::make_high_pass(48_000.0, 500.0).unwrap();
    let (writer, mut reader) = RtHandoff::new(Box::new(first), collector.handle(2));
    let mut filter = IirFilter::<f32>::new();
    writer.publish(Box::new(second));
    let audio = std::thread::spawn(move || {
        let mut block = [1.0_f32; 64];
        no_alloc(|| {
            filter.set_coefficients(*reader.latest());
            filter.process_samples(&mut block);
        });
        (filter, reader)
    });
    let (filter, _reader) = audio.join().unwrap();
    assert_eq!(filter.coefficients(), Some(second));
    assert_eq!(collector.collect(), 1);
}

#[test]
fn b5_iir_is_rt_safe_and_allocation_free() {
    fn rt<T: RtSafe>() {}
    rt::<IirCoefficients>();
    rt::<IirFilter<f32>>();
    rt::<IirFilter<F64x2>>();
    fn exercise<S: ControlSample>() {
        let mut block = [S::one(); 128];
        no_alloc(|| {
            let mut filter = IirFilter::<S>::new();
            for kind in KINDS {
                filter.set_coefficients(design(kind, 48_000.0, 700.0, 1.0, 2.0));
                filter.process_samples(&mut block);
                filter.process_single_sample_raw(S::one());
            }
            assert!(IirCoefficients::make_low_pass(0.0, 1.0).is_err());
            filter.reset();
            filter.make_inactive();
            filter.process_samples(&mut block);
        });
    }
    exercise::<f32>();
    exercise::<f64>();
    exercise::<F32x4>();
    exercise::<F64x2>();
}
