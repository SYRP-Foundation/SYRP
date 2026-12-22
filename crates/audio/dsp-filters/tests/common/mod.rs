// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Helpers shared by the integration tests.

use std::f64::consts::PI;

use syrp_dsp_core::Complex;

/// The three sample rates of the `filter` profile (master plan §9.3).
pub const SAMPLE_RATES: [f64; 3] = [44_100.0, 48_000.0, 96_000.0];

/// 61 frequencies from 20 Hz to 20 kHz, evenly spaced in pitch.
pub fn audio_band() -> impl Iterator<Item = f64> {
    (0..=60).map(|i| 20.0 * 1000.0_f64.powf(f64::from(i) / 60.0))
}

/// The `filter` profile: magnitude within ±0.01 dB and phase within ±0.1°. Where the expected
/// gain is below -120 dB only the magnitude is checked, against that floor.
#[track_caller]
pub fn assert_filter_profile(actual: Complex<f64>, expected: Complex<f64>, what: &str) {
    if expected.norm() < 1e-6 {
        assert!(actual.norm() < 2e-6, "{what}: {actual} should be silent");
        return;
    }
    let ratio = actual / expected;
    let (db, degrees) = (20.0 * ratio.norm().log10(), ratio.arg() * 180.0 / PI);
    assert!(db.abs() <= 0.01, "{what}: {db} dB off");
    assert!(degrees.abs() <= 0.1, "{what}: {degrees} degrees off");
}
