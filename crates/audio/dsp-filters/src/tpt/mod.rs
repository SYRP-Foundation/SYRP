// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Topology-preserving filters: analogue structures with trapezoidal integrators and no unit
//! delay in the feedback path (V. Zavalishin, *The Art of VA Filter Design*). Their state is
//! the integrators' charge, so parameters may change at every sample.

mod first_order;
mod state_variable;
mod svf;

pub use first_order::{FirstOrderTptFilter, FirstOrderTptFilterType};
pub use state_variable::{StateVariableFilter, StateVariableParameters};
pub use svf::{StateVariableTptFilter, StateVariableTptFilterType};

pub(crate) use first_order::{one_pole, one_pole_gain};
pub(crate) use svf::{Gains, Integrators};

use std::f64::consts::PI;

use syrp_dsp_core::{DspFloat, DspSample};

/// Cutoffs are held to this fraction of the sample rate, just below Nyquist.
const MAX_CUTOFF: f64 = 0.499;
/// The lowest cutoff in Hz.
const MIN_CUTOFF: f64 = 1e-3;

/// `tan(π f / fs)` per lane, with `f` held to the range the filters accept. NaN counts as the
/// lowest cutoff.
#[inline]
pub(crate) fn warp_lanes<S: DspSample<Element: DspFloat>>(cutoff: S, sample_rate: f64) -> S {
    S::from_fn(|l| {
        let f = cutoff.extract(l).to_f64();
        let f = f.max(MIN_CUTOFF).min(MAX_CUTOFF * sample_rate);
        S::Element::from_f64((PI * f / sample_rate).tan())
    })
}
