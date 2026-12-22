// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B6: parameter smoothing.

use std::time::Duration;

use syrp_plugin_api::{ParamIndex, ParamLayout, ParamRange, ParamSpec, Params, Smoothing};
use syrp_processors::ParamSmoothers;

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

/// One parameter over `range`, starting at `default`, prepared at `rate`.
fn one(
    range: ParamRange,
    default: f32,
    smoothing: Smoothing,
    rate: f64,
) -> (ParamIndex, Params, ParamSmoothers) {
    let mut layout = ParamLayout::new();
    let spec = ParamSpec::new("p", "P", range).with_default(f64::from(default));
    let index = layout.register(spec.with_smoothing(smoothing)).unwrap();
    let mut smoothers = ParamSmoothers::new(&layout).unwrap();
    smoothers.prepare(rate);
    let params = Params::new(&layout).unwrap();
    smoothers.update(&params);
    (index, params, smoothers)
}

#[test]
fn b6_ramps_take_exactly_the_declared_time() {
    // Rounding down would lose a sample for 9 ms: in `f64`, 0.009 * 48000 is just under 432.
    for (rate, ms, samples) in [
        (44_100.0, 20, 882),
        (48_000.0, 20, 960),
        (96_000.0, 20, 1920),
        (44_100.0, 10, 441),
        (48_000.0, 9, 432),
        (96_000.0, 9, 864),
    ] {
        let time = Duration::from_millis(ms);
        for smoothing in [Smoothing::Linear(time), Smoothing::Multiplicative(time)] {
            let (p, params, mut s) = one(ParamRange::new(1.0, 8.0), 1.0, smoothing, rate);
            params.set(p, 8.0);
            syrp_rt::no_alloc(|| {
                s.update(&params);
                for _ in 1..samples {
                    assert!(s.next(p) < 8.0);
                }
                assert!(s.is_smoothing(p));
                assert_eq!(s.next(p), 8.0, "{smoothing:?} at {rate}");
                assert!(!s.is_smoothing(p));
            });
        }
    }
}

#[test]
fn b6_multiplicative_ramps_keep_a_constant_ratio() {
    let time = Smoothing::Multiplicative(Duration::from_millis(3));
    for (range, from, to) in [
        (ParamRange::new(1.0, 8.0), 1.0, 8.0),
        (ParamRange::new(-8.0, -1.0), -1.0, -8.0),
    ] {
        let (p, params, mut s) = one(range, from, time, 1_000.0);
        params.set(p, to);
        s.update(&params);
        for expected in [2.0, 4.0, 8.0] {
            assert!((s.next(p).abs() - expected).abs() < 1e-5);
        }
    }
}

#[test]
fn b6_multiplicative_falls_back_to_linear_at_zero() {
    let time = Smoothing::Multiplicative(Duration::from_millis(4));
    for (start, end) in [(0.0, 4.0), (-4.0, 4.0)] {
        let (p, params, mut s) = one(ParamRange::new(start, end), 0.0, time, 1_000.0);
        params.set(p, 4.0);
        s.update(&params);
        let mut ramp = [0.0; 5];
        s.fill(p, &mut ramp);
        assert_eq!(ramp, [1.0, 2.0, 3.0, 4.0, 4.0]);
    }
    // A value written straight into `Params` outside the range cannot flip the sign.
    let (p, params, mut s) = one(ParamRange::new(1.0, 4.0), 4.0, time, 1_000.0);
    params.set(p, -5.0);
    s.update(&params);
    assert_eq!(s.skip(p, 4), 1.0);
}

#[test]
fn b6_parameters_without_smoothing_follow_at_once() {
    let (p, params, mut s) = one(ParamRange::new(0.0, 1.0), 0.0, Smoothing::None, 48_000.0);
    params.set(p, 0.75);
    assert_eq!(s.next(p), 0.0, "until the next update");
    s.update(&params);
    let mut ramp = [0.0; 3];
    s.fill(p, &mut ramp);
    assert_eq!((ramp, s.next(p), s.skip(p, 9)), ([0.75; 3], 0.75, 0.75));
    assert!(!s.is_smoothing(p));
}

#[test]
fn b6_next_skip_and_fill_agree() {
    let smoothing = Smoothing::Linear(Duration::from_millis(16));
    let (p, params, mut a) = one(ParamRange::new(0.0, 1.0), 0.0, smoothing, 1_000.0);
    params.set(p, 1.0);
    syrp_rt::no_alloc(|| a.update(&params));
    let (mut b, mut c) = (a.clone(), a.clone());
    let stepped: Vec<f32> = (0..20).map(|_| a.next(p)).collect();
    let mut filled = [0.0; 20];
    syrp_rt::no_alloc(|| b.fill(p, &mut filled));
    assert_eq!(stepped, filled);
    for end in [4, 8, 12, 16, 20] {
        assert!((syrp_rt::no_alloc(|| c.skip(p, 4)) - stepped[end - 1]).abs() < 1e-6);
    }
}

#[test]
fn b6_updates_keep_running_ramps_and_prepare_starts_without_one() {
    let smoothing = Smoothing::Linear(Duration::from_millis(4));
    let (p, params, mut s) = one(ParamRange::new(0.0, 8.0), 0.0, smoothing, 1_000.0);
    params.set(p, 4.0);
    s.update(&params);
    assert_eq!(s.skip(p, 2), 2.0);
    s.update(&params);
    assert_eq!(
        s.next(p),
        3.0,
        "an unchanged target does not restart the ramp"
    );
    params.set(p, 7.0);
    s.update(&params);
    assert_eq!(s.next(p), 4.0, "a new one starts from the current value");
    s.prepare(2_000.0);
    params.set(p, 5.0);
    s.update(&params);
    assert_eq!(s.next(p), 5.0, "the first update after prepare jumps");
}
