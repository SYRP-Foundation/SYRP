// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! IIR filters: [`ArrayCoefficients`], [`IirCoefficients`] and [`IirFilter`].
//!
//! Every design starts from an analogue prototype `H(s)` with its corner at `s = j` and maps
//! it with the bilinear transform, pre-warped so that the corner lands exactly on the
//! requested frequency. The second-order prototypes are the ones the *Audio EQ Cookbook*
//! (R. Bristow-Johnson) lists.

mod filter;

pub use filter::IirFilter;

use std::f64::consts::{FRAC_1_SQRT_2, PI};
use std::marker::PhantomData;
use std::sync::Arc;

use syrp_dsp_core::DspFloat;

use crate::error::positive;
use crate::response::evaluate;
use crate::{Coefficients, CoefficientsSource, FilterError};

/// The Q of a second-order Butterworth (maximally flat) low-pass or high-pass, `1/√2`. JUCE's
/// designs that take no Q use it.
///
/// ```
/// use syrp_dsp_filters::{BUTTERWORTH_Q, IirCoefficients};
/// let c = IirCoefficients::<f64>::make_low_pass(48_000.0, 1_000.0, BUTTERWORTH_Q)?;
/// let db = 20.0 * c.magnitude_for_frequency(1_000.0, 48_000.0).log10();
/// assert!((db + 3.0103).abs() < 1e-3); // -3 dB at the cutoff
/// # Ok::<(), syrp_dsp_filters::FilterError>(())
/// ```
pub const BUTTERWORTH_Q: f64 = FRAC_1_SQRT_2;

/// `tan(π f / fs)`, the pre-warped analogue corner, for a valid frequency.
pub(crate) fn warp(sample_rate: f64, frequency: f64) -> Result<f64, FilterError> {
    let valid = sample_rate.is_finite()
        && sample_rate > 0.0
        && frequency > 0.0
        && frequency < 0.5 * sample_rate;
    if valid {
        Ok((PI * frequency / sample_rate).tan())
    } else {
        Err(FilterError::FrequencyOutOfRange {
            frequency,
            sample_rate,
        })
    }
}

/// The bilinear transform of `(b[0] + b[1] s) / (a[0] + a[1] s)` for corner `n`, `a0 = 1`.
pub(crate) fn first_order<T: DspFloat>(n: f64, b: [f64; 2], a: [f64; 2]) -> [T; 4] {
    let map = |c: [f64; 2]| [c[0] * n + c[1], c[0] * n - c[1]];
    let (b, a) = (map(b), map(a));
    [b[0], b[1], a[0], a[1]].map(|c| T::from_f64(c / a[0]))
}

/// The bilinear transform of `(b[0] + b[1] s + b[2] s²) / (a[0] + a[1] s + a[2] s²)` for
/// corner `n`, `a0 = 1`.
pub(crate) fn second_order<T: DspFloat>(n: f64, b: [f64; 3], a: [f64; 3]) -> [T; 6] {
    let map = |c: [f64; 3]| {
        let (c0, c1, c2) = (c[0] * n * n, c[1] * n, c[2]);
        [c0 + c1 + c2, 2.0 * (c0 - c2), c0 - c1 + c2]
    };
    let (b, a) = (map(b), map(a));
    [b[0], b[1], b[2], a[0], a[1], a[2]].map(|c| T::from_f64(c / a[0]))
}

/// The filter designs as plain arrays (JUCE's `dsp::IIR::ArrayCoefficients`).
///
/// First-order designs return `[b0, b1, a0, a1]` and second-order ones
/// `[b0, b1, b2, a0, a1, a2]`, scaled so that `a0 = 1`. [`IirCoefficients`] has the same
/// designs with the same names. Everything is computed in `f64` and rounded to `T` once, and
/// nothing allocates.
///
/// All designs return [`FilterError::FrequencyOutOfRange`] unless the frequency is strictly
/// between 0 and half the sample rate, and [`FilterError::InvalidParameter`] unless `q` and
/// `gain_factor` are finite and positive.
///
/// ```
/// use syrp_dsp_filters::{ArrayCoefficients, IirCoefficients};
/// let raw = ArrayCoefficients::<f32>::make_notch(48_000.0, 50.0, 10.0)?;
/// assert_eq!(IirCoefficients::from_array(&raw)?, IirCoefficients::make_notch(48_000.0, 50.0, 10.0)?);
/// # Ok::<(), syrp_dsp_filters::FilterError>(())
/// ```
#[doc(alias = "dsp::IIR::ArrayCoefficients")]
#[derive(Debug, Clone, Copy)]
pub struct ArrayCoefficients<T>(PhantomData<T>);

impl<T: DspFloat> ArrayCoefficients<T> {
    /// A first-order low-pass: 1 at DC, -3 dB at `frequency`.
    ///
    /// # Errors
    /// See the type's documentation.
    ///
    /// ```
    /// let c = syrp_dsp_filters::ArrayCoefficients::<f64>::make_first_order_low_pass(48_000.0, 1_000.0)?;
    /// assert_eq!(c[2], 1.0); // a0
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "makeFirstOrderLowPass")]
    pub fn make_first_order_low_pass(
        sample_rate: f64,
        frequency: f64,
    ) -> Result<[T; 4], FilterError> {
        let n = warp(sample_rate, frequency)?;
        Ok(first_order(n, [1.0, 0.0], [1.0, 1.0]))
    }

    /// A first-order high-pass: 0 at DC, -3 dB at `frequency`, 1 at Nyquist.
    ///
    /// # Errors
    /// See the type's documentation.
    ///
    /// ```
    /// let c = syrp_dsp_filters::ArrayCoefficients::<f64>::make_first_order_high_pass(48_000.0, 1_000.0)?;
    /// assert_eq!(c[2], 1.0); // a0
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "makeFirstOrderHighPass")]
    pub fn make_first_order_high_pass(
        sample_rate: f64,
        frequency: f64,
    ) -> Result<[T; 4], FilterError> {
        let n = warp(sample_rate, frequency)?;
        Ok(first_order(n, [0.0, 1.0], [1.0, 1.0]))
    }

    /// A first-order all-pass: gain 1 everywhere, phase 0 at DC, -90° at `frequency` and -180° at
    /// Nyquist.
    ///
    /// # Errors
    /// See the type's documentation.
    ///
    /// ```
    /// let c = syrp_dsp_filters::ArrayCoefficients::<f64>::make_first_order_all_pass(48_000.0, 1_000.0)?;
    /// assert_eq!(c[2], 1.0); // a0
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "makeFirstOrderAllPass")]
    pub fn make_first_order_all_pass(
        sample_rate: f64,
        frequency: f64,
    ) -> Result<[T; 4], FilterError> {
        let n = warp(sample_rate, frequency)?;
        Ok(first_order(n, [1.0, -1.0], [1.0, 1.0]))
    }

    /// A second-order low-pass: 1 at DC and `q` at `frequency`.
    ///
    /// # Errors
    /// See the type's documentation.
    ///
    /// ```
    /// let c = syrp_dsp_filters::ArrayCoefficients::<f64>::make_low_pass(48_000.0, 1_000.0, 2.0)?;
    /// assert_eq!(c[3], 1.0); // a0
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "makeLowPass")]
    pub fn make_low_pass(sample_rate: f64, frequency: f64, q: f64) -> Result<[T; 6], FilterError> {
        let n = warp(sample_rate, frequency)?;
        let q = positive("Q", q)?;
        Ok(second_order(n, [1.0, 0.0, 0.0], [1.0, 1.0 / q, 1.0]))
    }

    /// A second-order high-pass: 1 at Nyquist and `q` at `frequency`.
    ///
    /// # Errors
    /// See the type's documentation.
    ///
    /// ```
    /// let c = syrp_dsp_filters::ArrayCoefficients::<f64>::make_high_pass(48_000.0, 1_000.0, 2.0)?;
    /// assert_eq!(c[3], 1.0); // a0
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "makeHighPass")]
    pub fn make_high_pass(sample_rate: f64, frequency: f64, q: f64) -> Result<[T; 6], FilterError> {
        let n = warp(sample_rate, frequency)?;
        let q = positive("Q", q)?;
        Ok(second_order(n, [0.0, 0.0, 1.0], [1.0, 1.0 / q, 1.0]))
    }

    /// A second-order band-pass centred on `frequency`, where its gain is 1 whatever the `q` (the
    /// cookbook's constant 0 dB peak gain form). The -3 dB bandwidth is about `frequency / q`.
    ///
    /// # Errors
    /// See the type's documentation.
    ///
    /// ```
    /// let c = syrp_dsp_filters::ArrayCoefficients::<f64>::make_band_pass(48_000.0, 1_000.0, 2.0)?;
    /// assert_eq!(c[3], 1.0); // a0
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "makeBandPass")]
    pub fn make_band_pass(sample_rate: f64, frequency: f64, q: f64) -> Result<[T; 6], FilterError> {
        let n = warp(sample_rate, frequency)?;
        let q = positive("Q", q)?;
        Ok(second_order(n, [0.0, 1.0 / q, 0.0], [1.0, 1.0 / q, 1.0]))
    }

    /// A second-order notch: 0 at `frequency`, 1 at DC and Nyquist. A higher `q` is narrower.
    ///
    /// # Errors
    /// See the type's documentation.
    ///
    /// ```
    /// let c = syrp_dsp_filters::ArrayCoefficients::<f64>::make_notch(48_000.0, 1_000.0, 2.0)?;
    /// assert_eq!(c[3], 1.0); // a0
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "makeNotch")]
    pub fn make_notch(sample_rate: f64, frequency: f64, q: f64) -> Result<[T; 6], FilterError> {
        let n = warp(sample_rate, frequency)?;
        let q = positive("Q", q)?;
        Ok(second_order(n, [1.0, 0.0, 1.0], [1.0, 1.0 / q, 1.0]))
    }

    /// A second-order all-pass: gain 1 everywhere, phase -180° at `frequency`. A higher `q` makes
    /// the phase turn faster.
    ///
    /// # Errors
    /// See the type's documentation.
    ///
    /// ```
    /// let c = syrp_dsp_filters::ArrayCoefficients::<f64>::make_all_pass(48_000.0, 1_000.0, 2.0)?;
    /// assert_eq!(c[3], 1.0); // a0
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "makeAllPass")]
    pub fn make_all_pass(sample_rate: f64, frequency: f64, q: f64) -> Result<[T; 6], FilterError> {
        let n = warp(sample_rate, frequency)?;
        let q = positive("Q", q)?;
        Ok(second_order(n, [1.0, -1.0 / q, 1.0], [1.0, 1.0 / q, 1.0]))
    }

    /// A second-order low shelf: `gain_factor` (a linear gain) at DC, its square root at
    /// `frequency` and 1 at Nyquist. `q` sets the steepness.
    ///
    /// # Errors
    /// See the type's documentation.
    ///
    /// ```
    /// let c = syrp_dsp_filters::ArrayCoefficients::<f64>::make_low_shelf(48_000.0, 1_000.0, 2.0, 4.0)?;
    /// assert_eq!(c[3], 1.0); // a0
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "makeLowShelf")]
    pub fn make_low_shelf(
        sample_rate: f64,
        frequency: f64,
        q: f64,
        gain_factor: f64,
    ) -> Result<[T; 6], FilterError> {
        let n = warp(sample_rate, frequency)?;
        let q = positive("Q", q)?;
        let a = positive("gain factor", gain_factor)?.sqrt();
        let r = a.sqrt();
        Ok(second_order(n, [a * a, a * r / q, a], [1.0, r / q, a]))
    }

    /// A second-order high shelf: 1 at DC, the square root of `gain_factor` (a linear gain) at
    /// `frequency` and `gain_factor` at Nyquist. `q` sets the steepness.
    ///
    /// # Errors
    /// See the type's documentation.
    ///
    /// ```
    /// let c = syrp_dsp_filters::ArrayCoefficients::<f64>::make_high_shelf(48_000.0, 1_000.0, 2.0, 4.0)?;
    /// assert_eq!(c[3], 1.0); // a0
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "makeHighShelf")]
    pub fn make_high_shelf(
        sample_rate: f64,
        frequency: f64,
        q: f64,
        gain_factor: f64,
    ) -> Result<[T; 6], FilterError> {
        let n = warp(sample_rate, frequency)?;
        let q = positive("Q", q)?;
        let a = positive("gain factor", gain_factor)?.sqrt();
        let r = a.sqrt();
        Ok(second_order(n, [a, a * r / q, a * a], [a, r / q, 1.0]))
    }

    /// A second-order peak (bell): `gain_factor` (a linear gain) at `frequency`, 1 at DC and
    /// Nyquist. A higher `q` is narrower.
    ///
    /// # Errors
    /// See the type's documentation.
    ///
    /// ```
    /// let c = syrp_dsp_filters::ArrayCoefficients::<f64>::make_peak_filter(48_000.0, 1_000.0, 2.0, 4.0)?;
    /// assert_eq!(c[3], 1.0); // a0
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "makePeakFilter")]
    pub fn make_peak_filter(
        sample_rate: f64,
        frequency: f64,
        q: f64,
        gain_factor: f64,
    ) -> Result<[T; 6], FilterError> {
        let n = warp(sample_rate, frequency)?;
        let q = positive("Q", q)?;
        let a = positive("gain factor", gain_factor)?.sqrt();
        Ok(second_order(
            n,
            [1.0, a / q, 1.0],
            [1.0, 1.0 / (a * q), 1.0],
        ))
    }
}

/// The coefficients of an IIR filter of any order up to [`MAX_ORDER`](Self::MAX_ORDER), with
/// JUCE's filter designs (`dsp::IIR::Coefficients`).
///
/// The transfer function is
/// `H(z) = (b0 + b1 z^-1 + ..) / (1 + a1 z^-1 + ..)`; the leading denominator coefficient is
/// always scaled to 1. The values are stored inline, so the type is `Copy` and designing or
/// copying one never allocates. Share a set between filters with an [`Arc`], and change the
/// set of a running filter with a
/// [`CoefficientsPublisher`](crate::CoefficientsPublisher). The default is order 0 with
/// gain 1, which passes audio through.
///
/// ```
/// use syrp_dsp_filters::IirCoefficients;
/// let c = IirCoefficients::<f32>::make_peak_filter(44_100.0, 1_000.0, 0.7, 2.0)?;
/// assert_eq!(c.order(), 2);
/// assert!((c.magnitude_for_frequency(1_000.0, 44_100.0) - 2.0).abs() < 1e-5);
/// # Ok::<(), syrp_dsp_filters::FilterError>(())
/// ```
#[doc(alias = "dsp::IIR::Coefficients")]
#[derive(Clone, Copy, PartialEq)]
pub struct IirCoefficients<T> {
    /// `b0..=b[order]`, then zeros.
    b: [T; LEN],
    /// `1, a1..=a[order]`, then zeros.
    a: [T; LEN],
    order: usize,
}

/// Coefficients per side at the highest order.
const LEN: usize = MAX_ORDER + 1;
/// [`IirCoefficients::MAX_ORDER`], for array lengths.
const MAX_ORDER: usize = 16;

impl<T: DspFloat> IirCoefficients<T> {
    /// The highest supported order, 16. Direct forms lose accuracy quickly as the order grows,
    /// so high-order filters are better built as a cascade of second-order sections.
    ///
    /// ```
    /// assert_eq!(syrp_dsp_filters::IirCoefficients::<f32>::MAX_ORDER, 16);
    /// ```
    pub const MAX_ORDER: usize = MAX_ORDER;

    /// Coefficients from `b0, b1, ..` and `a0, a1, ..`, which are divided by `a0`. The order
    /// is that of the longer side.
    ///
    /// # Errors
    /// [`FilterError::InvalidCoefficients`] if a side is empty or longer than
    /// `MAX_ORDER + 1`, `a0` is zero, or a value is not finite after the division.
    ///
    /// ```
    /// use syrp_dsp_filters::IirCoefficients;
    /// let c = IirCoefficients::new(&[2.0_f32], &[4.0, -2.0])?; // y[n] = x[n]/2 + y[n-1]/2
    /// assert_eq!((c.numerator(), c.denominator()), (&[0.5, 0.0][..], &[1.0, -0.5][..]));
    /// assert!(IirCoefficients::new(&[1.0_f32], &[0.0]).is_err());
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    pub fn new(numerator: &[T], denominator: &[T]) -> Result<Self, FilterError> {
        let error = FilterError::InvalidCoefficients {
            numerator: numerator.len(),
            denominator: denominator.len(),
        };
        let len = numerator.len().max(denominator.len());
        if numerator.is_empty() || denominator.is_empty() || len > LEN {
            return Err(error);
        }
        let mut c = Self {
            order: len - 1,
            ..Self::default()
        };
        let a0 = denominator[0].to_f64();
        for (side, given) in [(&mut c.b, numerator), (&mut c.a, denominator)] {
            for (to, from) in side.iter_mut().zip(given) {
                *to = T::from_f64(from.to_f64() / a0);
                if !to.to_f64().is_finite() {
                    return Err(error);
                }
            }
        }
        Ok(c)
    }

    /// A first-order low-pass: 1 at DC, -3 dB at `frequency`.
    ///
    /// # Errors
    /// See [`ArrayCoefficients`].
    ///
    /// ```
    /// let c = syrp_dsp_filters::IirCoefficients::<f64>::make_first_order_low_pass(48_000.0, 1_000.0)?;
    /// assert!((c.magnitude_for_frequency(0.0, 48_000.0) - 1.0).abs() < 1e-9);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "makeFirstOrderLowPass")]
    pub fn make_first_order_low_pass(
        sample_rate: f64,
        frequency: f64,
    ) -> Result<Self, FilterError> {
        let c = ArrayCoefficients::make_first_order_low_pass(sample_rate, frequency)?;
        Self::from_array(&c)
    }

    /// A first-order high-pass: 0 at DC, -3 dB at `frequency`, 1 at Nyquist.
    ///
    /// # Errors
    /// See [`ArrayCoefficients`].
    ///
    /// ```
    /// let c = syrp_dsp_filters::IirCoefficients::<f64>::make_first_order_high_pass(48_000.0, 1_000.0)?;
    /// assert!((c.magnitude_for_frequency(0.0, 48_000.0) - 0.0).abs() < 1e-9);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "makeFirstOrderHighPass")]
    pub fn make_first_order_high_pass(
        sample_rate: f64,
        frequency: f64,
    ) -> Result<Self, FilterError> {
        let c = ArrayCoefficients::make_first_order_high_pass(sample_rate, frequency)?;
        Self::from_array(&c)
    }

    /// A first-order all-pass: gain 1 everywhere, phase 0 at DC, -90° at `frequency` and -180° at
    /// Nyquist.
    ///
    /// # Errors
    /// See [`ArrayCoefficients`].
    ///
    /// ```
    /// let c = syrp_dsp_filters::IirCoefficients::<f64>::make_first_order_all_pass(48_000.0, 1_000.0)?;
    /// assert!((c.magnitude_for_frequency(5_000.0, 48_000.0) - 1.0).abs() < 1e-9);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "makeFirstOrderAllPass")]
    pub fn make_first_order_all_pass(
        sample_rate: f64,
        frequency: f64,
    ) -> Result<Self, FilterError> {
        let c = ArrayCoefficients::make_first_order_all_pass(sample_rate, frequency)?;
        Self::from_array(&c)
    }

    /// A second-order low-pass: 1 at DC and `q` at `frequency`.
    ///
    /// # Errors
    /// See [`ArrayCoefficients`].
    ///
    /// ```
    /// let c = syrp_dsp_filters::IirCoefficients::<f64>::make_low_pass(48_000.0, 1_000.0, 2.0)?;
    /// assert!((c.magnitude_for_frequency(1_000.0, 48_000.0) - 2.0).abs() < 1e-9);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "makeLowPass")]
    pub fn make_low_pass(sample_rate: f64, frequency: f64, q: f64) -> Result<Self, FilterError> {
        let c = ArrayCoefficients::make_low_pass(sample_rate, frequency, q)?;
        Self::from_array(&c)
    }

    /// A second-order high-pass: 1 at Nyquist and `q` at `frequency`.
    ///
    /// # Errors
    /// See [`ArrayCoefficients`].
    ///
    /// ```
    /// let c = syrp_dsp_filters::IirCoefficients::<f64>::make_high_pass(48_000.0, 1_000.0, 2.0)?;
    /// assert!((c.magnitude_for_frequency(1_000.0, 48_000.0) - 2.0).abs() < 1e-9);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "makeHighPass")]
    pub fn make_high_pass(sample_rate: f64, frequency: f64, q: f64) -> Result<Self, FilterError> {
        let c = ArrayCoefficients::make_high_pass(sample_rate, frequency, q)?;
        Self::from_array(&c)
    }

    /// A second-order band-pass centred on `frequency`, where its gain is 1 whatever the `q` (the
    /// cookbook's constant 0 dB peak gain form). The -3 dB bandwidth is about `frequency / q`.
    ///
    /// # Errors
    /// See [`ArrayCoefficients`].
    ///
    /// ```
    /// let c = syrp_dsp_filters::IirCoefficients::<f64>::make_band_pass(48_000.0, 1_000.0, 2.0)?;
    /// assert!((c.magnitude_for_frequency(1_000.0, 48_000.0) - 1.0).abs() < 1e-9);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "makeBandPass")]
    pub fn make_band_pass(sample_rate: f64, frequency: f64, q: f64) -> Result<Self, FilterError> {
        let c = ArrayCoefficients::make_band_pass(sample_rate, frequency, q)?;
        Self::from_array(&c)
    }

    /// A second-order notch: 0 at `frequency`, 1 at DC and Nyquist. A higher `q` is narrower.
    ///
    /// # Errors
    /// See [`ArrayCoefficients`].
    ///
    /// ```
    /// let c = syrp_dsp_filters::IirCoefficients::<f64>::make_notch(48_000.0, 1_000.0, 2.0)?;
    /// assert!((c.magnitude_for_frequency(1_000.0, 48_000.0) - 0.0).abs() < 1e-9);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "makeNotch")]
    pub fn make_notch(sample_rate: f64, frequency: f64, q: f64) -> Result<Self, FilterError> {
        let c = ArrayCoefficients::make_notch(sample_rate, frequency, q)?;
        Self::from_array(&c)
    }

    /// A second-order all-pass: gain 1 everywhere, phase -180° at `frequency`. A higher `q` makes
    /// the phase turn faster.
    ///
    /// # Errors
    /// See [`ArrayCoefficients`].
    ///
    /// ```
    /// let c = syrp_dsp_filters::IirCoefficients::<f64>::make_all_pass(48_000.0, 1_000.0, 2.0)?;
    /// assert!((c.magnitude_for_frequency(3_000.0, 48_000.0) - 1.0).abs() < 1e-9);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "makeAllPass")]
    pub fn make_all_pass(sample_rate: f64, frequency: f64, q: f64) -> Result<Self, FilterError> {
        let c = ArrayCoefficients::make_all_pass(sample_rate, frequency, q)?;
        Self::from_array(&c)
    }

    /// A second-order low shelf: `gain_factor` (a linear gain) at DC, its square root at
    /// `frequency` and 1 at Nyquist. `q` sets the steepness.
    ///
    /// # Errors
    /// See [`ArrayCoefficients`].
    ///
    /// ```
    /// let c = syrp_dsp_filters::IirCoefficients::<f64>::make_low_shelf(48_000.0, 1_000.0, 2.0, 4.0)?;
    /// assert!((c.magnitude_for_frequency(0.0, 48_000.0) - 4.0).abs() < 1e-9);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "makeLowShelf")]
    pub fn make_low_shelf(
        sample_rate: f64,
        frequency: f64,
        q: f64,
        gain_factor: f64,
    ) -> Result<Self, FilterError> {
        let c = ArrayCoefficients::make_low_shelf(sample_rate, frequency, q, gain_factor)?;
        Self::from_array(&c)
    }

    /// A second-order high shelf: 1 at DC, the square root of `gain_factor` (a linear gain) at
    /// `frequency` and `gain_factor` at Nyquist. `q` sets the steepness.
    ///
    /// # Errors
    /// See [`ArrayCoefficients`].
    ///
    /// ```
    /// let c = syrp_dsp_filters::IirCoefficients::<f64>::make_high_shelf(48_000.0, 1_000.0, 2.0, 4.0)?;
    /// assert!((c.magnitude_for_frequency(1_000.0, 48_000.0) - 2.0).abs() < 1e-9);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "makeHighShelf")]
    pub fn make_high_shelf(
        sample_rate: f64,
        frequency: f64,
        q: f64,
        gain_factor: f64,
    ) -> Result<Self, FilterError> {
        let c = ArrayCoefficients::make_high_shelf(sample_rate, frequency, q, gain_factor)?;
        Self::from_array(&c)
    }

    /// A second-order peak (bell): `gain_factor` (a linear gain) at `frequency`, 1 at DC and
    /// Nyquist. A higher `q` is narrower.
    ///
    /// # Errors
    /// See [`ArrayCoefficients`].
    ///
    /// ```
    /// let c = syrp_dsp_filters::IirCoefficients::<f64>::make_peak_filter(48_000.0, 1_000.0, 2.0, 4.0)?;
    /// assert!((c.magnitude_for_frequency(1_000.0, 48_000.0) - 4.0).abs() < 1e-9);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "makePeakFilter")]
    pub fn make_peak_filter(
        sample_rate: f64,
        frequency: f64,
        q: f64,
        gain_factor: f64,
    ) -> Result<Self, FilterError> {
        let c = ArrayCoefficients::make_peak_filter(sample_rate, frequency, q, gain_factor)?;
        Self::from_array(&c)
    }

    /// From an [`ArrayCoefficients`] array: the `b` half, then the `a` half.
    ///
    /// # Errors
    /// As [`new`](Self::new); an array of odd length has halves of different length.
    ///
    /// ```
    /// use syrp_dsp_filters::{ArrayCoefficients, IirCoefficients};
    /// let raw = ArrayCoefficients::<f32>::make_first_order_low_pass(48_000.0, 50.0)?;
    /// assert_eq!(IirCoefficients::from_array(&raw)?.denominator(), &raw[2..]);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    pub fn from_array(array: &[T]) -> Result<Self, FilterError> {
        let (b, a) = array.split_at(array.len() / 2);
        Self::new(b, a)
    }

    /// The filter order: the highest power of `z^-1`.
    ///
    /// ```
    /// let c = syrp_dsp_filters::IirCoefficients::<f32>::make_first_order_all_pass(48_000.0, 10.0)?;
    /// assert_eq!(c.order(), 1);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "getFilterOrder")]
    #[must_use]
    pub fn order(&self) -> usize {
        self.order
    }

    /// `b0..=b[order]`.
    ///
    /// ```
    /// use syrp_dsp_filters::IirCoefficients;
    /// assert_eq!(IirCoefficients::<f32>::default().numerator(), &[1.0]);
    /// ```
    #[doc(alias = "getRawCoefficients")]
    #[must_use]
    pub fn numerator(&self) -> &[T] {
        &self.b[..=self.order]
    }

    /// `a0..=a[order]`, where `a0` is 1.
    ///
    /// ```
    /// use syrp_dsp_filters::IirCoefficients;
    /// assert_eq!(IirCoefficients::<f32>::default().denominator(), &[1.0]);
    /// ```
    #[doc(alias = "getRawCoefficients")]
    #[must_use]
    pub fn denominator(&self) -> &[T] {
        &self.a[..=self.order]
    }

    /// The linear gain at `frequency` Hz when running at `sample_rate` Hz.
    ///
    /// ```
    /// use syrp_dsp_filters::IirCoefficients;
    /// let c = IirCoefficients::<f64>::make_high_shelf(48_000.0, 4_000.0, 0.7, 0.25)?;
    /// assert!((c.magnitude_for_frequency(24_000.0, 48_000.0) - 0.25).abs() < 1e-9);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "getMagnitudeForFrequency")]
    #[must_use]
    pub fn magnitude_for_frequency(&self, frequency: f64, sample_rate: f64) -> f64 {
        evaluate(self.numerator(), frequency, sample_rate).norm()
            / evaluate(self.denominator(), frequency, sample_rate).norm()
    }

    /// The phase shift at `frequency` Hz in radians, in `-π..=π`; negative is a lag.
    ///
    /// ```
    /// use std::f64::consts::FRAC_PI_2;
    /// use syrp_dsp_filters::IirCoefficients;
    /// let c = IirCoefficients::<f64>::make_first_order_all_pass(48_000.0, 300.0)?;
    /// assert!((c.phase_for_frequency(300.0, 48_000.0) + FRAC_PI_2).abs() < 1e-9);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "getPhaseForFrequency")]
    #[must_use]
    pub fn phase_for_frequency(&self, frequency: f64, sample_rate: f64) -> f64 {
        (evaluate(self.numerator(), frequency, sample_rate)
            / evaluate(self.denominator(), frequency, sample_rate))
        .arg()
    }

    /// [`magnitude_for_frequency`](Self::magnitude_for_frequency) for each of `frequencies`,
    /// over the length both slices have.
    ///
    /// ```
    /// use syrp_dsp_filters::{BUTTERWORTH_Q, IirCoefficients};
    /// let c = IirCoefficients::<f32>::make_high_pass(48_000.0, 100.0, BUTTERWORTH_Q)?;
    /// let mut gains = [0.0; 2];
    /// c.magnitudes_for_frequencies(&[10.0, 10_000.0], &mut gains, 48_000.0);
    /// assert!(gains[0] < 0.02 && gains[1] > 0.99);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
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
    /// use syrp_dsp_filters::IirCoefficients;
    /// let mut phases = [1.0; 2];
    /// IirCoefficients::<f32>::default().phases_for_frequencies(&[10.0, 99.0], &mut phases, 48_000.0);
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

impl<T: DspFloat> Default for IirCoefficients<T> {
    fn default() -> Self {
        let mut unit = [T::zero(); LEN];
        unit[0] = T::one();
        Self {
            b: unit,
            a: unit,
            order: 0,
        }
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for IirCoefficients<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IirCoefficients")
            .field("numerator", &&self.b[..=self.order])
            .field("denominator", &&self.a[..=self.order])
            .finish()
    }
}

impl<T> From<IirCoefficients<T>> for CoefficientsSource<IirCoefficients<T>> {
    fn from(coefficients: IirCoefficients<T>) -> Self {
        Self::from(Arc::new(coefficients))
    }
}

impl<T> crate::shared::sealed::Sealed for IirCoefficients<T> {}

impl<T: DspFloat> Coefficients for IirCoefficients<T> {
    fn state_size(&self) -> usize {
        MAX_ORDER
    }
}
