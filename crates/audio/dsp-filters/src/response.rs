// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Frequency responses of transfer functions in `z^-1`.

use std::f64::consts::TAU;

use syrp_dsp_core::{Complex, DspFloat};

/// `Σ c[k] z^-k` at `z = e^(jω)` for `frequency` in Hz.
pub(crate) fn evaluate<T: DspFloat>(c: &[T], frequency: f64, sample_rate: f64) -> Complex<f64> {
    let z1 = Complex::from_polar(1.0, -TAU * frequency / sample_rate);
    c.iter()
        .rev()
        .fold(Complex::new(0.0, 0.0), |acc, &c| acc * z1 + c.to_f64())
}
