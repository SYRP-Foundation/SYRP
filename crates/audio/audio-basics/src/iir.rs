// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Second-order IIR filters (spec WP-2.1-16 B3): [`IirCoefficients`] designs a response and
//! [`IirFilter`] runs it over a stream, one channel per lane.
//!
//! **Design source.** The designs follow Robert Bristow-Johnson's public *Audio EQ Cookbook*
//! (<https://www.w3.org/TR/audio-eq-cookbook/>), with bandwidth given as `Q` everywhere,
//! shelves included. Syrp's choices where JUCE's documentation is silent:
//! - the default `Q` is `1/sqrt(2)` ([`DEFAULT_Q`]), the maximally flat Butterworth response;
//! - the band-pass is the cookbook's constant 0 dB peak gain variant;
//! - `gain` is a linear amplitude factor, so the cookbook's `A` is `sqrt(gain)`.
//!
//! **Structure.** The recursion is a transposed direct form II written with the delta operator
//! `z - 1`. In exact arithmetic it gives the same output as the plain form, also while
//! coefficients change. In `f32` it stores the small distances of the poles and zeros from
//! `z = 1` rather than numbers near 2, so filters of a few hertz stay stable and accurate.
//! Within a few hertz of half the sample rate, prefer `f64`.
//!
//! JUCE's `IIRFilter` locks so that another thread can change its coefficients. Here
//! [`IirFilter::set_coefficients`] takes `&mut self` and there is no lock; publish new
//! coefficients to the audio thread through [`syrp_rt::RtHandoff`]:
//!
//! ```
//! use syrp_audio_basics::iir::{IirCoefficients, IirFilter};
//! use syrp_rt::{Collector, RtHandoff};
//!
//! let mut collector = Collector::new();
//! let start = IirCoefficients::make_low_pass(48_000.0, 1_000.0)?;
//! let (editor, mut audio) = RtHandoff::new(Box::new(start), collector.handle(8));
//! // Message thread:
//! editor.publish(Box::new(IirCoefficients::make_low_pass(48_000.0, 4_000.0)?));
//! // Audio thread, at the start of each block:
//! let mut filter = IirFilter::<f32>::new();
//! let mut block = [0.5_f32; 64];
//! filter.set_coefficients(*audio.latest());
//! filter.process_samples(&mut block);
//! // Message thread, now and then: free the coefficients that were replaced.
//! collector.collect();
//! # Ok::<(), syrp_audio_basics::iir::IirError>(())
//! ```

use core::f64::consts::{FRAC_1_SQRT_2, PI};
use core::fmt;

use syrp_error::{Diagnostic, ErrorCode};
use syrp_rt::RtSafe;

use crate::control::ControlSample;

/// The `Q` of the designs that do not take one: `1/sqrt(2)`, a Butterworth response.
///
/// ```
/// use syrp_audio_basics::iir::{DEFAULT_Q, IirCoefficients};
/// assert_eq!(
///     IirCoefficients::make_low_pass(48_000.0, 500.0),
///     IirCoefficients::make_low_pass_q(48_000.0, 500.0, DEFAULT_Q),
/// );
/// ```
pub const DEFAULT_Q: f64 = FRAC_1_SQRT_2;

/// Errors from designing [`IirCoefficients`], catalogued in `errors/audio.toml`.
///
/// ```
/// use syrp_audio_basics::iir::{IirCoefficients, IirError};
/// use syrp_error::Diagnostic;
/// let err = IirCoefficients::make_low_pass(48_000.0, 24_000.0).unwrap_err();
/// assert_eq!(err, IirError::InvalidFrequency);
/// assert_eq!(err.code().as_str(), "SYRP-AUDIO-0011");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum IirError {
    /// The sample rate is not finite and positive, or the frequency is not strictly between
    /// zero and half the sample rate (`SYRP-AUDIO-0011`).
    InvalidFrequency,
    /// `Q` is not finite and positive (`SYRP-AUDIO-0012`).
    InvalidQ,
    /// The gain factor is not finite and positive (`SYRP-AUDIO-0013`).
    InvalidGain,
    /// A coefficient is NaN or too large for `f32` once divided by `a0`
    /// (`SYRP-AUDIO-0014`).
    NotRepresentable,
}

impl fmt::Display for IirError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidFrequency => {
                "filter frequency must be above 0 and below half of a finite sample rate"
            }
            Self::InvalidQ => "filter Q must be finite and > 0",
            Self::InvalidGain => "filter gain factor must be finite and > 0",
            Self::NotRepresentable => "filter coefficients are not finite in f32",
        })
    }
}

impl std::error::Error for IirError {}

impl Diagnostic for IirError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::InvalidFrequency => "SYRP-AUDIO-0011",
            Self::InvalidQ => "SYRP-AUDIO-0012",
            Self::InvalidGain => "SYRP-AUDIO-0013",
            Self::NotRepresentable => "SYRP-AUDIO-0014",
        })
    }
}

/// The five normalised coefficients of a second-order filter,
/// `H(z) = (b0 + b1 z^-1 + b2 z^-2) / (1 + a1 z^-1 + a2 z^-2)`, held in `f64`.
///
/// The `make_*` functions design common responses. They are RT-safe, but use trigonometric
/// functions, so prefer to call them when a parameter changes rather than per sample. The
/// default value is all zeros, which produces silence.
///
/// ```
/// use syrp_audio_basics::iir::IirCoefficients;
/// let c = IirCoefficients::make_peak_filter(48_000.0, 1_000.0, 1.0, 2.0)?;
/// let [b0, b1, b2, a1, a2] = c.to_array();
/// let dc_gain = (b0 + b1 + b2) / (1.0 + a1 + a2);
/// assert!((dc_gain - 1.0).abs() < 1e-9);
/// # Ok::<(), syrp_audio_basics::iir::IirError>(())
/// ```
#[doc(alias = "IIRCoefficients")]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct IirCoefficients {
    b: [f64; 3],
    a: [f64; 2],
}

/// `cos(w)`, `1 - cos(w)`, `1 + cos(w)` and `alpha` for one design.
struct Angle {
    cos: f64,
    one_minus_cos: f64,
    one_plus_cos: f64,
    alpha: f64,
}

impl Angle {
    fn new(sample_rate: f64, frequency: f64, q: f64) -> Result<Self, IirError> {
        let rate_ok = sample_rate.is_finite() && sample_rate > 0.0;
        if !rate_ok || !(frequency > 0.0 && frequency < sample_rate * 0.5) {
            return Err(IirError::InvalidFrequency);
        }
        if !(q.is_finite() && q > 0.0) {
            return Err(IirError::InvalidQ);
        }
        // Half-angle forms keep full precision at very low and very high frequencies.
        let (sin_half, cos_half) = (PI * (frequency / sample_rate)).sin_cos();
        Ok(Self {
            cos: (cos_half - sin_half) * (cos_half + sin_half),
            one_minus_cos: 2.0 * sin_half * sin_half,
            one_plus_cos: 2.0 * cos_half * cos_half,
            alpha: sin_half * cos_half / q,
        })
    }

    /// A design whose denominator is the plain resonator `1 + alpha, -2 cos, 1 - alpha`.
    fn resonator(&self, b: [f64; 3]) -> Result<IirCoefficients, IirError> {
        let a = [1.0 + self.alpha, -2.0 * self.cos, 1.0 - self.alpha];
        IirCoefficients::from_raw(b, a)
    }
}

/// The cookbook's `A`, the square root of the amplitude factor.
fn root_gain(gain: f64) -> Result<f64, IirError> {
    if gain.is_finite() && gain > 0.0 {
        Ok(gain.sqrt())
    } else {
        Err(IirError::InvalidGain)
    }
}

impl IirCoefficients {
    /// Coefficients for a custom filter from the numerator `b` and denominator `a` of its
    /// transfer function, both in rising powers of `z^-1`. Everything is divided by `a[0]`.
    /// Stability is not checked.
    ///
    /// # Errors
    /// [`IirError::NotRepresentable`] if a normalised coefficient is NaN or beyond the range
    /// of `f32`, for example because `a[0]` is zero.
    ///
    /// ```
    /// use syrp_audio_basics::iir::IirCoefficients;
    /// let c = IirCoefficients::from_raw([2.0, 0.0, 0.0], [4.0, -2.0, 0.0])?;
    /// assert_eq!(c.to_array(), [0.5, 0.0, 0.0, -0.5, 0.0]);
    /// # Ok::<(), syrp_audio_basics::iir::IirError>(())
    /// ```
    pub fn from_raw(b: [f64; 3], a: [f64; 3]) -> Result<Self, IirError> {
        let [a0, a1, a2] = a;
        let (b, a) = (b.map(|x| x / a0), [a1 / a0, a2 / a0]);
        let fits = |x: &f64| x.abs() <= f64::from(f32::MAX);
        if a0.is_finite() && b.iter().all(fits) && a.iter().all(fits) {
            Ok(Self { b, a })
        } else {
            Err(IirError::NotRepresentable)
        }
    }

    /// The normalised coefficients `[b0, b1, b2, a1, a2]`.
    ///
    /// ```
    /// assert_eq!(syrp_audio_basics::iir::IirCoefficients::default().to_array(), [0.0; 5]);
    /// ```
    #[must_use]
    pub fn to_array(&self) -> [f64; 5] {
        let ([b0, b1, b2], [a1, a2]) = (self.b, self.a);
        [b0, b1, b2, a1, a2]
    }

    /// A low-pass filter with [`DEFAULT_Q`].
    ///
    /// # Errors
    /// [`IirError::InvalidFrequency`]: see [`make_low_pass_q`](Self::make_low_pass_q).
    ///
    /// ```
    /// # use syrp_audio_basics::iir::IirCoefficients;
    /// assert!(IirCoefficients::make_low_pass(44_100.0, 200.0).is_ok());
    /// ```
    #[doc(alias = "makeLowPass")]
    pub fn make_low_pass(sample_rate: f64, frequency: f64) -> Result<Self, IirError> {
        Self::make_low_pass_q(sample_rate, frequency, DEFAULT_Q)
    }

    /// A low-pass filter: unity gain at DC, and a gain of `q` at `frequency`.
    ///
    /// # Errors
    /// Like every design here: [`IirError::InvalidFrequency`] unless
    /// `0 < frequency < sample_rate / 2`, [`IirError::InvalidQ`] unless `q` is finite and
    /// positive, and [`IirError::NotRepresentable`] if extreme values overflow.
    ///
    /// ```
    /// # use syrp_audio_basics::iir::{IirCoefficients, IirError};
    /// assert!(IirCoefficients::make_low_pass_q(44_100.0, 200.0, 4.0).is_ok());
    /// let bad = IirCoefficients::make_low_pass_q(44_100.0, 200.0, 0.0);
    /// assert_eq!(bad, Err(IirError::InvalidQ));
    /// ```
    #[doc(alias = "makeLowPass")]
    pub fn make_low_pass_q(sample_rate: f64, frequency: f64, q: f64) -> Result<Self, IirError> {
        let w = Angle::new(sample_rate, frequency, q)?;
        let edge = w.one_minus_cos * 0.5;
        w.resonator([edge, w.one_minus_cos, edge])
    }

    /// A high-pass filter with [`DEFAULT_Q`].
    ///
    /// # Errors
    /// [`IirError::InvalidFrequency`]: see [`make_low_pass_q`](Self::make_low_pass_q).
    ///
    /// ```
    /// # use syrp_audio_basics::iir::IirCoefficients;
    /// assert!(IirCoefficients::make_high_pass(44_100.0, 5.0).is_ok());
    /// ```
    #[doc(alias = "makeHighPass")]
    pub fn make_high_pass(sample_rate: f64, frequency: f64) -> Result<Self, IirError> {
        Self::make_high_pass_q(sample_rate, frequency, DEFAULT_Q)
    }

    /// A high-pass filter: silence at DC, and a gain of `q` at `frequency`.
    ///
    /// # Errors
    /// See [`make_low_pass_q`](Self::make_low_pass_q).
    ///
    /// ```
    /// # use syrp_audio_basics::iir::IirCoefficients;
    /// let [b0, b1, b2, ..] = IirCoefficients::make_high_pass_q(44_100.0, 80.0, 1.0)?.to_array();
    /// assert_eq!(b0 + b1 + b2, 0.0);
    /// # Ok::<(), syrp_audio_basics::iir::IirError>(())
    /// ```
    #[doc(alias = "makeHighPass")]
    pub fn make_high_pass_q(sample_rate: f64, frequency: f64, q: f64) -> Result<Self, IirError> {
        let w = Angle::new(sample_rate, frequency, q)?;
        let edge = w.one_plus_cos * 0.5;
        w.resonator([edge, -w.one_plus_cos, edge])
    }

    /// A band-pass filter with [`DEFAULT_Q`].
    ///
    /// # Errors
    /// [`IirError::InvalidFrequency`]: see [`make_low_pass_q`](Self::make_low_pass_q).
    ///
    /// ```
    /// # use syrp_audio_basics::iir::IirCoefficients;
    /// assert!(IirCoefficients::make_band_pass(44_100.0, 1_000.0).is_ok());
    /// ```
    #[doc(alias = "makeBandPass")]
    pub fn make_band_pass(sample_rate: f64, frequency: f64) -> Result<Self, IirError> {
        Self::make_band_pass_q(sample_rate, frequency, DEFAULT_Q)
    }

    /// A band-pass filter with unity gain at `frequency`; a higher `q` is narrower.
    ///
    /// # Errors
    /// See [`make_low_pass_q`](Self::make_low_pass_q).
    ///
    /// ```
    /// # use syrp_audio_basics::iir::IirCoefficients;
    /// assert!(IirCoefficients::make_band_pass_q(44_100.0, 1_000.0, 8.0).is_ok());
    /// ```
    #[doc(alias = "makeBandPass")]
    pub fn make_band_pass_q(sample_rate: f64, frequency: f64, q: f64) -> Result<Self, IirError> {
        let w = Angle::new(sample_rate, frequency, q)?;
        w.resonator([w.alpha, 0.0, -w.alpha])
    }

    /// A notch filter with [`DEFAULT_Q`].
    ///
    /// # Errors
    /// [`IirError::InvalidFrequency`]: see [`make_low_pass_q`](Self::make_low_pass_q).
    ///
    /// ```
    /// # use syrp_audio_basics::iir::IirCoefficients;
    /// assert!(IirCoefficients::make_notch_filter(44_100.0, 50.0).is_ok());
    /// ```
    #[doc(alias = "makeNotchFilter")]
    pub fn make_notch_filter(sample_rate: f64, frequency: f64) -> Result<Self, IirError> {
        Self::make_notch_filter_q(sample_rate, frequency, DEFAULT_Q)
    }

    /// A notch filter: silence at `frequency`, unity gain far from it; a higher `q` is
    /// narrower.
    ///
    /// # Errors
    /// See [`make_low_pass_q`](Self::make_low_pass_q).
    ///
    /// ```
    /// # use syrp_audio_basics::iir::IirCoefficients;
    /// assert!(IirCoefficients::make_notch_filter_q(44_100.0, 50.0, 30.0).is_ok());
    /// ```
    #[doc(alias = "makeNotchFilter")]
    pub fn make_notch_filter_q(sample_rate: f64, frequency: f64, q: f64) -> Result<Self, IirError> {
        let w = Angle::new(sample_rate, frequency, q)?;
        w.resonator([1.0, -2.0 * w.cos, 1.0])
    }

    /// An all-pass filter with [`DEFAULT_Q`].
    ///
    /// # Errors
    /// [`IirError::InvalidFrequency`]: see [`make_low_pass_q`](Self::make_low_pass_q).
    ///
    /// ```
    /// # use syrp_audio_basics::iir::IirCoefficients;
    /// assert!(IirCoefficients::make_all_pass(44_100.0, 700.0).is_ok());
    /// ```
    #[doc(alias = "makeAllPass")]
    pub fn make_all_pass(sample_rate: f64, frequency: f64) -> Result<Self, IirError> {
        Self::make_all_pass_q(sample_rate, frequency, DEFAULT_Q)
    }

    /// An all-pass filter: unity gain everywhere, with the phase inverted at `frequency`.
    ///
    /// # Errors
    /// See [`make_low_pass_q`](Self::make_low_pass_q).
    ///
    /// ```
    /// # use syrp_audio_basics::iir::IirCoefficients;
    /// let [b0, _, b2, _, a2] = IirCoefficients::make_all_pass_q(44_100.0, 700.0, 2.0)?.to_array();
    /// assert_eq!((b0, b2), (a2, 1.0));
    /// # Ok::<(), syrp_audio_basics::iir::IirError>(())
    /// ```
    #[doc(alias = "makeAllPass")]
    pub fn make_all_pass_q(sample_rate: f64, frequency: f64, q: f64) -> Result<Self, IirError> {
        let w = Angle::new(sample_rate, frequency, q)?;
        w.resonator([1.0 - w.alpha, -2.0 * w.cos, 1.0 + w.alpha])
    }

    /// A low-shelf filter: `gain` (linear; above 1 boosts, below 1 cuts) at low frequencies,
    /// unity at high ones, and `sqrt(gain)` near `cutoff` for the default `q`.
    ///
    /// # Errors
    /// [`IirError::InvalidGain`] unless `gain` is finite and positive; otherwise see
    /// [`make_low_pass_q`](Self::make_low_pass_q).
    ///
    /// ```
    /// use syrp_audio_basics::iir::{DEFAULT_Q, IirCoefficients};
    /// let c = IirCoefficients::make_low_shelf(48_000.0, 200.0, DEFAULT_Q, 2.0)?;
    /// let [b0, b1, b2, a1, a2] = c.to_array();
    /// assert!(((b0 + b1 + b2) / (1.0 + a1 + a2) - 2.0).abs() < 1e-9);
    /// # Ok::<(), syrp_audio_basics::iir::IirError>(())
    /// ```
    #[doc(alias = "makeLowShelf")]
    pub fn make_low_shelf(
        sample_rate: f64,
        cutoff: f64,
        q: f64,
        gain: f64,
    ) -> Result<Self, IirError> {
        let w = Angle::new(sample_rate, cutoff, q)?;
        let g = root_gain(gain)?;
        // (g + 1) -/+ (g - 1) cos, written with the precise half-angle terms.
        let zeros = g * w.one_minus_cos + w.one_plus_cos;
        let poles = g * w.one_plus_cos + w.one_minus_cos;
        let slope = 2.0 * g.sqrt() * w.alpha;
        Self::from_raw(
            [
                g * (zeros + slope),
                2.0 * g * (g * w.one_minus_cos - w.one_plus_cos),
                g * (zeros - slope),
            ],
            [
                poles + slope,
                2.0 * (w.one_minus_cos - g * w.one_plus_cos),
                poles - slope,
            ],
        )
    }

    /// A high-shelf filter: `gain` (linear; above 1 boosts, below 1 cuts) at high
    /// frequencies, unity at low ones, and `sqrt(gain)` near `cutoff` for the default `q`.
    ///
    /// # Errors
    /// See [`make_low_shelf`](Self::make_low_shelf).
    ///
    /// ```
    /// use syrp_audio_basics::iir::{DEFAULT_Q, IirCoefficients};
    /// let c = IirCoefficients::make_high_shelf(48_000.0, 8_000.0, DEFAULT_Q, 0.5)?;
    /// let [b0, b1, b2, a1, a2] = c.to_array();
    /// assert!(((b0 - b1 + b2) / (1.0 - a1 + a2) - 0.5).abs() < 1e-9);
    /// # Ok::<(), syrp_audio_basics::iir::IirError>(())
    /// ```
    #[doc(alias = "makeHighShelf")]
    pub fn make_high_shelf(
        sample_rate: f64,
        cutoff: f64,
        q: f64,
        gain: f64,
    ) -> Result<Self, IirError> {
        let w = Angle::new(sample_rate, cutoff, q)?;
        let g = root_gain(gain)?;
        let zeros = g * w.one_plus_cos + w.one_minus_cos;
        let poles = g * w.one_minus_cos + w.one_plus_cos;
        let slope = 2.0 * g.sqrt() * w.alpha;
        Self::from_raw(
            [
                g * (zeros + slope),
                2.0 * g * (w.one_minus_cos - g * w.one_plus_cos),
                g * (zeros - slope),
            ],
            [
                poles + slope,
                2.0 * (g * w.one_minus_cos - w.one_plus_cos),
                poles - slope,
            ],
        )
    }

    /// A peak filter: `gain` (linear; above 1 boosts, below 1 cuts) at `centre`, unity far
    /// from it; a higher `q` is narrower. `gain` and `1 / gain` with the same `q` cancel.
    ///
    /// # Errors
    /// See [`make_low_shelf`](Self::make_low_shelf).
    ///
    /// ```
    /// # use syrp_audio_basics::iir::{IirCoefficients, IirError};
    /// assert!(IirCoefficients::make_peak_filter(48_000.0, 1_000.0, 2.0, 4.0).is_ok());
    /// let bad = IirCoefficients::make_peak_filter(48_000.0, 1_000.0, 2.0, 0.0);
    /// assert_eq!(bad, Err(IirError::InvalidGain));
    /// ```
    #[doc(alias = "makePeakFilter")]
    pub fn make_peak_filter(
        sample_rate: f64,
        centre: f64,
        q: f64,
        gain: f64,
    ) -> Result<Self, IirError> {
        let w = Angle::new(sample_rate, centre, q)?;
        let g = root_gain(gain)?;
        let (boost, cut) = (w.alpha * g, w.alpha / g);
        Self::from_raw(
            [1.0 + boost, -2.0 * w.cos, 1.0 - boost],
            [1.0 + cut, -2.0 * w.cos, 1.0 - cut],
        )
    }
}

/// A second-order IIR filter for one stream, or for one stream per lane of a pack.
///
/// A new filter is inactive: it passes samples through unchanged until
/// [`set_coefficients`](Self::set_coefficients). The state is inline, so everything here is
/// RT-safe. This one type covers JUCE's `IIRFilter` and `SingleThreadedIIRFilter`: it has no
/// lock, and the [module docs](self) show how to change coefficients from another thread.
///
/// ```
/// use syrp_audio_basics::iir::{IirCoefficients, IirFilter};
/// use syrp_simd::{F32x4, Sample};
/// // Four channels at once.
/// let mut filter = IirFilter::<F32x4>::new();
/// filter.set_coefficients(IirCoefficients::make_high_pass(48_000.0, 100.0)?);
/// let mut block = [F32x4::from_array([1.0, 0.5, 0.0, -1.0]); 4800];
/// filter.process_samples(&mut block);
/// assert!(block[4799].to_array().iter().all(|x| x.abs() < 1e-4));
/// # Ok::<(), syrp_audio_basics::iir::IirError>(())
/// ```
#[doc(alias = "IIRFilter")]
#[doc(alias = "IIRFilterBase")]
#[doc(alias = "SingleThreadedIIRFilter")]
#[derive(Clone, Copy, Debug)]
pub struct IirFilter<S: ControlSample> {
    coefficients: Option<IirCoefficients>,
    taps: Taps<S>,
    state: [S; 2],
}

/// The transfer function in powers of `z - 1`: numerator `direct, num[0], num[1]` and
/// denominator `1, den[0], den[1]`.
#[derive(Clone, Copy, Debug)]
struct Taps<S> {
    direct: S,
    num: [S; 2],
    den: [S; 2],
}

impl<S: ControlSample> Taps<S> {
    fn new(c: &IirCoefficients) -> Self {
        let ([b0, b1, b2], [a1, a2]) = (c.b, c.a);
        Self {
            direct: S::from_f64(b0),
            num: [2.0 * b0 + b1, b0 + b1 + b2].map(S::from_f64),
            den: [2.0 + a1, 1.0 + a1 + a2].map(S::from_f64),
        }
    }

    #[inline(always)]
    fn tick(&self, state: &mut [S; 2], x: S) -> S {
        let y = self.direct * x + state[0];
        state[0] += state[1] + (self.num[0] * x - self.den[0] * y);
        state[1] += self.num[1] * x - self.den[1] * y;
        y
    }
}

// SAFETY: plain `Copy` data with no destructor. Designing is `f64` arithmetic, and filtering is
// bounded arithmetic over the caller's slice: no allocation, lock, blocking or I/O.
unsafe impl RtSafe for IirCoefficients {}
// SAFETY: as above.
unsafe impl<S: ControlSample> RtSafe for IirFilter<S> {}

impl<S: ControlSample> Default for IirFilter<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S: ControlSample> IirFilter<S> {
    /// The response of an inactive filter.
    const PASS_THROUGH: IirCoefficients = IirCoefficients {
        b: [1.0, 0.0, 0.0],
        a: [0.0, 0.0],
    };

    /// An inactive filter with cleared state.
    ///
    /// ```
    /// let mut f = syrp_audio_basics::iir::IirFilter::<f32>::new();
    /// assert_eq!(f.process_single_sample_raw(0.25), 0.25);
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self {
            coefficients: None,
            taps: Taps::new(&Self::PASS_THROUGH),
            state: [S::zero(); 2],
        }
    }

    /// Activates the filter with `coefficients` in every lane. The state is kept, so
    /// coefficients can change while a stream plays.
    ///
    /// ```
    /// use syrp_audio_basics::iir::{IirCoefficients, IirFilter};
    /// let mut f = IirFilter::<f64>::new();
    /// f.set_coefficients(IirCoefficients::from_raw([0.5, 0.0, 0.0], [1.0, 0.0, 0.0])?);
    /// assert_eq!(f.process_single_sample_raw(1.0), 0.5);
    /// # Ok::<(), syrp_audio_basics::iir::IirError>(())
    /// ```
    #[doc(alias = "setCoefficients")]
    pub fn set_coefficients(&mut self, coefficients: IirCoefficients) {
        self.taps = Taps::new(&coefficients);
        self.coefficients = Some(coefficients);
    }

    /// The coefficients in use, or `None` while the filter is inactive.
    ///
    /// ```
    /// use syrp_audio_basics::iir::{IirCoefficients, IirFilter};
    /// let mut f = IirFilter::<f32>::new();
    /// assert_eq!(f.coefficients(), None);
    /// f.set_coefficients(IirCoefficients::default());
    /// assert_eq!(f.coefficients(), Some(IirCoefficients::default()));
    /// ```
    #[doc(alias = "getCoefficients")]
    #[must_use]
    pub fn coefficients(&self) -> Option<IirCoefficients> {
        self.coefficients
    }

    /// Makes the filter pass samples through unchanged, and clears its state.
    ///
    /// ```
    /// use syrp_audio_basics::iir::{IirCoefficients, IirFilter};
    /// let mut f = IirFilter::<f32>::new();
    /// f.set_coefficients(IirCoefficients::default()); // silence
    /// f.make_inactive();
    /// assert_eq!(f.process_single_sample_raw(1.0), 1.0);
    /// ```
    #[doc(alias = "makeInactive")]
    pub fn make_inactive(&mut self) {
        *self = Self::new();
    }

    /// Clears the state for a new stream and keeps the coefficients.
    ///
    /// ```
    /// use syrp_audio_basics::iir::{IirCoefficients, IirFilter};
    /// let mut f = IirFilter::<f32>::new();
    /// f.set_coefficients(IirCoefficients::make_low_pass(48_000.0, 100.0)?);
    /// let first = f.process_single_sample_raw(1.0);
    /// f.reset();
    /// assert_eq!(f.process_single_sample_raw(1.0), first);
    /// # Ok::<(), syrp_audio_basics::iir::IirError>(())
    /// ```
    pub fn reset(&mut self) {
        self.state = [S::zero(); 2];
    }

    /// Filters one sample. An inactive filter returns it unchanged.
    ///
    /// ```
    /// use syrp_audio_basics::iir::{IirCoefficients, IirFilter};
    /// let mut f = IirFilter::<f32>::new();
    /// f.set_coefficients(IirCoefficients::from_raw([0.0, 1.0, 0.0], [1.0, 0.0, 0.0])?);
    /// // A one-sample delay.
    /// assert_eq!([3.0, 5.0].map(|x| f.process_single_sample_raw(x)), [0.0, 3.0]);
    /// # Ok::<(), syrp_audio_basics::iir::IirError>(())
    /// ```
    #[doc(alias = "processSingleSampleRaw")]
    #[inline(always)]
    pub fn process_single_sample_raw(&mut self, sample: S) -> S {
        self.taps.tick(&mut self.state, sample)
    }

    /// Filters a block in place. Splitting a stream into blocks does not change the result.
    ///
    /// ```
    /// use syrp_audio_basics::iir::{IirCoefficients, IirFilter};
    /// let mut f = IirFilter::<f32>::new();
    /// f.set_coefficients(IirCoefficients::make_low_pass(48_000.0, 5_000.0)?);
    /// let mut block = [1.0_f32; 480];
    /// f.process_samples(&mut block);
    /// assert!((block[479] - 1.0).abs() < 1e-5);
    /// # Ok::<(), syrp_audio_basics::iir::IirError>(())
    /// ```
    #[doc(alias = "processSamples")]
    #[inline(always)]
    pub fn process_samples(&mut self, samples: &mut [S]) {
        if self.coefficients.is_none() {
            return;
        }
        let (taps, mut state) = (self.taps, self.state);
        for x in samples {
            *x = taps.tick(&mut state, *x);
        }
        self.state = state;
    }
}
