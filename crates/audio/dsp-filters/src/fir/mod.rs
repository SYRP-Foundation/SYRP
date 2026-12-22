// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! FIR filters: [`FirCoefficients`] and [`FirFilter`].

mod filter;

pub use filter::FirFilter;

use std::sync::Arc;

use syrp_dsp_core::DspFloat;

use crate::response::evaluate;
use crate::{Coefficients, CoefficientsSource, FilterError};

/// The taps of an FIR filter (JUCE's `dsp::FIR::Coefficients`):
/// `y[n] = h[0] x[n] + h[1] x[n-1] + ..`.
///
/// Building or cloning a set allocates; do it off the audio thread and share it with an
/// [`Arc`] or a [`CoefficientsPublisher`](crate::CoefficientsPublisher).
///
/// ```
/// use syrp_dsp_filters::FirCoefficients;
/// let average = FirCoefficients::new(&[0.5_f32, 0.5])?;
/// assert_eq!(average.order(), 1);
/// assert!((average.magnitude_for_frequency(0.0, 48_000.0) - 1.0).abs() < 1e-12);
/// assert!(average.magnitude_for_frequency(24_000.0, 48_000.0) < 1e-12);
/// # Ok::<(), syrp_dsp_filters::FilterError>(())
/// ```
#[doc(alias = "dsp::FIR::Coefficients")]
#[derive(Debug, Clone, PartialEq)]
pub struct FirCoefficients<T> {
    /// Never empty, every value finite.
    taps: Vec<T>,
}

impl<T: DspFloat> FirCoefficients<T> {
    /// A filter with a copy of `taps`, `h[0]` first.
    ///
    /// # Errors
    /// [`FilterError::InvalidCoefficients`] if `taps` is empty or holds a value that is not
    /// finite; [`FilterError::CannotAllocate`] if the copy cannot be allocated.
    ///
    /// ```
    /// use syrp_dsp_filters::FirCoefficients;
    /// assert_eq!(FirCoefficients::new(&[1.0_f64, -1.0])?.taps(), &[1.0, -1.0]);
    /// assert!(FirCoefficients::<f64>::new(&[]).is_err());
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    pub fn new(taps: &[T]) -> Result<Self, FilterError> {
        let mut copy = crate::error::vec_with_capacity("FIR taps", taps.len())?;
        copy.extend_from_slice(taps);
        Self::from_vec(copy)
    }

    /// A filter that takes over `taps`, `h[0]` first.
    ///
    /// # Errors
    /// [`FilterError::InvalidCoefficients`] as for [`new`](Self::new).
    ///
    /// ```
    /// use syrp_dsp_filters::FirCoefficients;
    /// assert!(FirCoefficients::from_vec(vec![1.0_f32, f32::NAN]).is_err());
    /// ```
    pub fn from_vec(taps: Vec<T>) -> Result<Self, FilterError> {
        if taps.is_empty() || taps.iter().any(|t| !t.to_f64().is_finite()) {
            return Err(FilterError::InvalidCoefficients {
                numerator: taps.len(),
                denominator: 1,
            });
        }
        Ok(Self { taps })
    }

    /// The taps, `h[0]` first.
    ///
    /// ```
    /// use syrp_dsp_filters::FirCoefficients;
    /// assert_eq!(FirCoefficients::<f32>::default().taps(), &[1.0]);
    /// ```
    #[doc(alias = "getRawCoefficients")]
    #[must_use]
    pub fn taps(&self) -> &[T] {
        &self.taps
    }

    /// The filter order: the number of taps minus one.
    ///
    /// ```
    /// use syrp_dsp_filters::FirCoefficients;
    /// assert_eq!(FirCoefficients::new(&[0.25_f32; 4])?.order(), 3);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "getFilterOrder")]
    #[must_use]
    pub fn order(&self) -> usize {
        self.taps.len() - 1
    }

    /// The delay in samples, the same at every frequency, of a linear-phase filter:
    /// `order / 2`. `None` if the taps are neither symmetric nor antisymmetric, in which case
    /// the delay depends on the frequency. Every
    /// linear-phase filter delays audio by this much; a host that compensates latency needs
    /// it, since [`FirFilter`] itself adds none.
    ///
    /// ```
    /// use syrp_dsp_filters::FirCoefficients;
    /// assert_eq!(FirCoefficients::new(&[1.0_f32, 2.0, 1.0])?.group_delay_samples(), Some(1.0));
    /// assert_eq!(FirCoefficients::new(&[1.0_f32, 2.0])?.group_delay_samples(), None);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[must_use]
    pub fn group_delay_samples(&self) -> Option<f64> {
        let mirrored = || self.taps.iter().zip(self.taps.iter().rev());
        let linear = mirrored().all(|(&a, &b)| a == b) || mirrored().all(|(&a, &b)| a == -b);
        linear.then(|| self.order() as f64 / 2.0)
    }

    /// Divides every tap by the sum of the squared taps. Taps that are all zero stay as they
    /// are. (Whether JUCE's `normalise` divides by this sum or by its square root is an open
    /// question in the crate's `AGENTS.md`.)
    ///
    /// ```
    /// use syrp_dsp_filters::FirCoefficients;
    /// let mut c = FirCoefficients::new(&[1.0_f32, 1.0])?;
    /// c.normalise();
    /// assert_eq!(c.taps(), &[0.5, 0.5]);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    pub fn normalise(&mut self) {
        let energy: f64 = self.taps.iter().map(|t| t.to_f64().powi(2)).sum();
        let scaled = |t: T| T::from_f64(t.to_f64() / energy);
        if self.taps.iter().all(|&t| scaled(t).to_f64().is_finite()) {
            self.taps.iter_mut().for_each(|t| *t = scaled(*t));
        }
    }

    /// The linear gain at `frequency` Hz when running at `sample_rate` Hz.
    ///
    /// ```
    /// use syrp_dsp_filters::FirCoefficients;
    /// let c = FirCoefficients::new(&[1.0_f64, -1.0])?;
    /// assert!((c.magnitude_for_frequency(24_000.0, 48_000.0) - 2.0).abs() < 1e-12);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "getMagnitudeForFrequency")]
    #[must_use]
    pub fn magnitude_for_frequency(&self, frequency: f64, sample_rate: f64) -> f64 {
        evaluate(&self.taps, frequency, sample_rate).norm()
    }

    /// The phase shift at `frequency` Hz in radians, in `-π..=π`; negative is a lag.
    ///
    /// ```
    /// use syrp_dsp_filters::FirCoefficients;
    /// let one_sample = FirCoefficients::new(&[0.0_f64, 1.0])?;
    /// let quarter_turn = one_sample.phase_for_frequency(12_000.0, 48_000.0);
    /// assert!((quarter_turn + std::f64::consts::FRAC_PI_2).abs() < 1e-12);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "getPhaseForFrequency")]
    #[must_use]
    pub fn phase_for_frequency(&self, frequency: f64, sample_rate: f64) -> f64 {
        evaluate(&self.taps, frequency, sample_rate).arg()
    }

    /// [`magnitude_for_frequency`](Self::magnitude_for_frequency) for each of `frequencies`,
    /// over the length both slices have.
    ///
    /// ```
    /// use syrp_dsp_filters::FirCoefficients;
    /// let mut gains = [0.0; 2];
    /// FirCoefficients::<f32>::default().magnitudes_for_frequencies(&[1.0, 9.0], &mut gains, 48_000.0);
    /// assert_eq!(gains, [1.0; 2]);
    /// ```
    #[doc(alias = "getMagnitudeForFrequencyArray")]
    pub fn magnitudes_for_frequencies(
        &self,
        frequencies: &[f64],
        magnitudes: &mut [f64],
        sample_rate: f64,
    ) {
        for (m, &f) in magnitudes.iter_mut().zip(frequencies) {
            *m = self.magnitude_for_frequency(f, sample_rate);
        }
    }

    /// [`phase_for_frequency`](Self::phase_for_frequency) for each of `frequencies`, over the
    /// length both slices have.
    ///
    /// ```
    /// use syrp_dsp_filters::FirCoefficients;
    /// let mut phases = [1.0; 2];
    /// FirCoefficients::<f32>::default().phases_for_frequencies(&[1.0, 9.0], &mut phases, 48_000.0);
    /// assert_eq!(phases, [0.0; 2]);
    /// ```
    #[doc(alias = "getPhaseForFrequencyArray")]
    pub fn phases_for_frequencies(
        &self,
        frequencies: &[f64],
        phases: &mut [f64],
        sample_rate: f64,
    ) {
        for (p, &f) in phases.iter_mut().zip(frequencies) {
            *p = self.phase_for_frequency(f, sample_rate);
        }
    }
}

impl<T: DspFloat> Default for FirCoefficients<T> {
    /// The single tap 1, which passes audio through.
    fn default() -> Self {
        Self {
            taps: vec![T::one()],
        }
    }
}

impl<T> crate::shared::sealed::Sealed for FirCoefficients<T> {}

impl<T: DspFloat> Coefficients for FirCoefficients<T> {
    /// The number of taps.
    fn state_size(&self) -> usize {
        self.taps.len()
    }
}

impl<T> From<FirCoefficients<T>> for CoefficientsSource<FirCoefficients<T>> {
    fn from(coefficients: FirCoefficients<T>) -> Self {
        Self::from(Arc::new(coefficients))
    }
}
