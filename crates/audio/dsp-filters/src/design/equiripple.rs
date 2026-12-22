// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The equiripple half-band FIR.

use std::f64::consts::{PI, TAU};

use syrp_dsp_core::DspFloat;

use super::{Edges, check_order, fir};
use crate::error::vec_with_capacity;
use crate::{FilterError, FirCoefficients};

/// The most free taps of the equiripple design: an order of 4,094.
const MAX_FREE_TAPS: usize = 1_024;

/// The best approximation, in the largest-error sense, of a half-band passband by `n` free
/// taps.
///
/// The amplitude is `A(ω) = 1/2 + x R(x²)` with `x = cos ω` and `R` a polynomial of degree
/// `n - 1`; its stopband error mirrors its passband error. So with `t = x²` the design is
/// one weighted Chebyshev problem, `min max |√t R(t) - 1/2|` for `t` in `[t0, 1]`, which the
/// Remez exchange solves. `R` is held as its values at the reference points.
struct Equiripple {
    /// `n + 1` reference points, increasing.
    nodes: Vec<f64>,
    /// Barycentric weights of the first `n` nodes, and `R` there.
    weights: Vec<f64>,
    values: Vec<f64>,
    ripple: f64,
}

impl Equiripple {
    fn new(n: usize, t0: f64) -> Result<Self, FilterError> {
        // Chebyshev points are already close to the solution.
        let point = |i: f64, count: f64| 0.5 * (1.0 + t0 - (1.0 - t0) * (PI * i / count).cos());
        let buffer = || vec_with_capacity::<f64>("Remez exchange", n + 1);
        let mut s = Self {
            nodes: buffer()?,
            weights: buffer()?,
            values: buffer()?,
            ripple: 0.0,
        };
        s.nodes.extend((0..=n).map(|i| point(i as f64, n as f64)));
        let mut next = buffer()?;
        let grid = 16 * n;
        for _ in 0..30 {
            s.interpolate(4.0 / (1.0 - t0));
            // One extremum of the error per sign change; keep the largest of each run.
            next.clear();
            let (mut best, mut best_error) = (t0, s.error(t0));
            let mut largest = best_error.abs();
            for g in 1..=grid {
                let t = point(g as f64, grid as f64);
                let e = s.error(t);
                largest = largest.max(e.abs());
                if e * best_error < 0.0 {
                    if next.len() == n {
                        break;
                    }
                    next.push(best);
                    (best, best_error) = (t, e);
                } else if e.abs() > best_error.abs() {
                    (best, best_error) = (t, e);
                }
            }
            next.push(best);
            // Rounding noise hides extrema only once the ripple is as small as it can get.
            if next.len() < n + 1 || largest <= s.ripple.abs() * (1.0 + 1e-6) {
                s.ripple = largest;
                break;
            }
            s.nodes.copy_from_slice(&next);
        }
        Ok(s)
    }

    /// Finds the `R` and ripple whose weighted error alternates on the nodes. `scale` keeps
    /// the products of node distances near 1.
    fn interpolate(&mut self, scale: f64) {
        let n = self.nodes.len() - 1;
        let product = |i: usize, count: usize| -> f64 {
            let others = (0..count).filter(|&j| j != i);
            let p: f64 = others
                .map(|j| (self.nodes[i] - self.nodes[j]) * scale)
                .product();
            1.0 / p
        };
        let (mut top, mut bottom, mut sign) = (0.0, 0.0, 1.0);
        for i in 0..=n {
            let (w, root) = (product(i, n + 1), self.nodes[i].sqrt());
            top += w * 0.5 / root;
            bottom += w * sign / root;
            sign = -sign;
        }
        self.ripple = top / bottom;
        self.weights.clear();
        self.values.clear();
        let mut sign = 1.0;
        for i in 0..n {
            self.weights.push(product(i, n));
            let root = self.nodes[i].sqrt();
            self.values.push((0.5 - sign * self.ripple) / root);
            sign = -sign;
        }
    }

    /// `R(t)`, by the barycentric formula.
    fn value(&self, t: f64) -> f64 {
        let (mut top, mut bottom) = (0.0, 0.0);
        for ((&node, &w), &v) in self.nodes.iter().zip(&self.weights).zip(&self.values) {
            if t == node {
                return v;
            }
            let c = w / (t - node);
            top += c * v;
            bottom += c;
        }
        top / bottom
    }

    fn error(&self, t: f64) -> f64 {
        0.5 - t.sqrt() * self.value(t)
    }
}

/// The shortest equiripple half-band low-pass with a ripple of at most `ripple`.
pub(super) fn equiripple<T: DspFloat>(
    edges: Edges,
    ripple: f64,
) -> Result<FirCoefficients<T>, FilterError> {
    let t0 = (TAU * edges.pass).cos().powi(2);
    // The ripple shrinks with every tap: find the smallest count by bracketing and bisection.
    let (mut low, mut high) = (0, 1);
    let mut solution = Equiripple::new(1, t0)?;
    while solution.ripple > ripple {
        if high == MAX_FREE_TAPS {
            check_order(usize::MAX, 1)?;
        }
        low = high;
        high = (2 * high).min(MAX_FREE_TAPS);
        solution = Equiripple::new(high, t0)?;
    }
    while high - low > 1 {
        let middle = low + (high - low) / 2;
        let candidate = Equiripple::new(middle, t0)?;
        if candidate.ripple > ripple {
            low = middle;
        } else {
            high = middle;
            solution = candidate;
        }
    }
    // The odd cosine coefficients, by an inverse DFT of `x R(x²)` sampled at `4n` points
    // around the circle; symmetry leaves the first quarter.
    let n = high;
    let step = PI / (2 * n) as f64;
    let mut samples = vec_with_capacity("Remez exchange", n)?;
    samples.extend((0..n).map(|j| {
        let x = (step * j as f64).cos();
        let half = if j == 0 { 0.5 } else { 1.0 };
        half * x * solution.value(x * x)
    }));
    fir::symmetric(4 * n - 2, |_, m| {
        let k = m as usize;
        if k == 0 {
            0.5
        } else if k.is_multiple_of(2) {
            0.0
        } else {
            let sum: f64 = samples
                .iter()
                .enumerate()
                // Reduced first, so that the angle stays exact.
                .map(|(j, s)| s * (step * ((j * k) % (4 * n)) as f64).cos())
                .sum();
            sum / n as f64
        }
    })
}
