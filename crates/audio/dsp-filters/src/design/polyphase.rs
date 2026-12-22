// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The half-band IIR made of two all-pass branches.

use std::f64::consts::PI;

use syrp_dsp_core::special::{elliptic_integral_k, sne};
use syrp_dsp_core::{Complex, DspFloat};

use super::{Edges, check_order};
use crate::error::vec_with_capacity;
use crate::{FilterError, IirCoefficients};

/// A half-band low-pass as two all-pass branches (JUCE's
/// `FilterDesign::IIRPolyphaseAllpassStructure`):
/// `H(z) = (D(z) + E(z)) / 2`, where the direct path `D` and the delayed path `E` are cascades
/// of `(α + z^-2) / (1 + α z^-2)`, and `E` starts with a delay of one sample.
/// The plain sum of the two paths has a passband gain of 2 (6 dB), so halve it.
///
/// ```
/// use syrp_dsp_filters::{FilterDesign, IirFilter};
/// let s = FilterDesign::<f32>::design_iir_lowpass_half_band_polyphase_allpass_method(0.1, -60.0)?;
/// // Run both branches on the same input and average them.
/// let mut direct: Vec<_> = s.direct_path().iter().map(|&c| IirFilter::<f32>::new(c)).collect();
/// let mut delayed: Vec<_> = s.delayed_path().iter().map(|&c| IirFilter::<f32>::new(c)).collect();
/// let mut y = 0.0;
/// for _ in 0..200 {
///     let d = direct.iter_mut().fold(1.0, |x, f| f.process_sample(x));
///     let e = delayed.iter_mut().fold(1.0, |x, f| f.process_sample(x));
///     y = 0.5 * (d + e);
/// }
/// assert!((y - 1.0).abs() < 1e-5); // DC passes
/// # Ok::<(), syrp_dsp_filters::FilterError>(())
/// ```
#[doc(alias = "dsp::FilterDesign::IIRPolyphaseAllpassStructure")]
#[derive(Debug, Clone, PartialEq)]
pub struct PolyphaseAllpass<T> {
    direct: Vec<IirCoefficients<T>>,
    delayed: Vec<IirCoefficients<T>>,
    alpha: Vec<f64>,
}

impl<T: DspFloat> PolyphaseAllpass<T> {
    /// The all-pass sections of the direct path.
    ///
    /// ```
    /// let s = syrp_dsp_filters::FilterDesign::<f32>
    ///     ::design_iir_lowpass_half_band_polyphase_allpass_method(0.1, -60.0)?;
    /// assert_eq!(s.direct_path()[0].numerator()[0], s.alpha()[0] as f32);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "directPath")]
    #[must_use]
    pub fn direct_path(&self) -> &[IirCoefficients<T>] {
        &self.direct
    }

    /// The delayed path: a one-sample delay, then its all-pass sections.
    ///
    /// ```
    /// let s = syrp_dsp_filters::FilterDesign::<f32>
    ///     ::design_iir_lowpass_half_band_polyphase_allpass_method(0.1, -60.0)?;
    /// assert_eq!(s.delayed_path()[0].numerator(), &[0.0, 1.0]);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "delayedPath")]
    #[must_use]
    pub fn delayed_path(&self) -> &[IirCoefficients<T>] {
        &self.delayed
    }

    /// Every section's `α`, increasing. The first belongs to the direct path, the second to
    /// the delayed path, and so on in turn.
    ///
    /// ```
    /// let s = syrp_dsp_filters::FilterDesign::<f32>
    ///     ::design_iir_lowpass_half_band_polyphase_allpass_method(0.1, -60.0)?;
    /// assert!(s.alpha().is_sorted() && s.alpha().iter().all(|a| (0.0..1.0).contains(a)));
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[must_use]
    pub fn alpha(&self) -> &[f64] {
        &self.alpha
    }

    /// The linear gain at `frequency` Hz when running at `sample_rate` Hz.
    ///
    /// ```
    /// let s = syrp_dsp_filters::FilterDesign::<f64>
    ///     ::design_iir_lowpass_half_band_polyphase_allpass_method(0.1, -60.0)?;
    /// let at_the_middle = s.magnitude_for_frequency(12_000.0, 48_000.0);
    /// assert!((at_the_middle - 0.5_f64.sqrt()).abs() < 1e-9);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[must_use]
    pub fn magnitude_for_frequency(&self, frequency: f64, sample_rate: f64) -> f64 {
        let path = |sections: &[IirCoefficients<T>]| {
            let phase: f64 = sections
                .iter()
                .map(|c| c.phase_for_frequency(frequency, sample_rate))
                .sum();
            Complex::from_polar(1.0, phase)
        };
        (path(&self.direct) + path(&self.delayed)).norm() / 2.0
    }
}

/// The elliptic half-band filter of odd order `n` has all its poles on the imaginary `z`
/// axis, which splits it into two all-pass branches in `z²` (R. A. Valenzuela and A. G.
/// Constantinides, *Digital signal processing schemes for efficient interpolation and
/// decimation*, 1983). `(n - 1) / 2` sections reach a stopband gain of `stopband`.
pub(super) fn polyphase_allpass<T: DspFloat>(
    edges: Edges,
    stopband: f64,
) -> Result<PolyphaseAllpass<T>, FilterError> {
    // The bilinear transform puts the band edges at `√k` and `1/√k`.
    let k = (PI * edges.pass).tan().powi(2);
    // Power complementarity ties the passband ripple to the stopband: `k1 = ep / es`.
    let k1 = stopband * stopband / (1.0 - stopband * stopband);
    let ((quarter, quarter_c), (quarter1, quarter1_c)) =
        (elliptic_integral_k(k), elliptic_integral_k(k1));
    let exact = quarter1_c * quarter / (quarter1 * quarter_c);
    let sections = (((exact - 1e-9).ceil() - 1.0) / 2.0).ceil().max(1.0) as usize;
    let order = check_order(2 * sections + 1, 1)?;

    let mut alpha = vec_with_capacity("all-pass sections", sections)?;
    let mut direct = vec_with_capacity("all-pass sections", sections.div_ceil(2))?;
    let mut delayed = vec_with_capacity("all-pass sections", sections / 2 + 1)?;
    delayed.push(IirCoefficients::new(&[T::zero(), T::one()], &[T::one()])?);
    for i in 1..=sections {
        let u = 2.0 * i as f64 / order as f64;
        let w2 = k * sne(Complex::new(u, 0.0), k).re.powi(2);
        let r = ((1.0 - w2 * k) * (1.0 - w2 / k)).sqrt() / (1.0 + w2);
        let a = (1.0 - r) / (1.0 + r);
        let (one, zero, t) = (T::one(), T::zero(), T::from_f64(a));
        let section = IirCoefficients::new(&[t, zero, one], &[one, zero, t])?;
        if i % 2 == 1 {
            direct.push(section);
        } else {
            delayed.push(section);
        }
        alpha.push(a);
    }
    Ok(PolyphaseAllpass {
        direct,
        delayed,
        alpha,
    })
}
