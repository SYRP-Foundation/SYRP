// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`FilterDesign`]: low-pass filters from specifications.

mod equiripple;
mod fir;
mod iir;
mod polyphase;

pub use polyphase::PolyphaseAllpass;

use std::marker::PhantomData;

use syrp_dsp_core::DspFloat;

use crate::FilterError;

/// Designs low-pass filters from specifications (JUCE's `dsp::FilterDesign`).
///
/// FIR designs return linear-phase [`FirCoefficients`](crate::FirCoefficients); IIR designs return a cascade of
/// second-order sections (and a first-order one for odd orders) to run one after another.
/// All of them allocate, so design off the audio thread.
///
/// # Conventions
/// - `frequency` is the middle of the transition band. Where a design takes a
///   `transition_width` (a fraction of the sample rate), the passband ends at
///   `frequency - transition_width * sample_rate / 2` and the stopband starts the same
///   distance above. Both must lie strictly between 0 and half the sample rate.
/// - Amplitudes are gains in decibels, so they are negative: a `stopband_db` of -60 asks
///   for a gain of at most 0.001 in the stopband.
///
/// # Errors
/// Every design returns [`FilterError::FrequencyOutOfRange`] for a band edge outside that
/// range, [`FilterError::InvalidParameter`] for any other bad argument or a specification
/// that needs an order above [`MAX_ORDER`](Self::MAX_ORDER), and
/// [`FilterError::CannotAllocate`] if memory runs out.
///
/// ```
/// use syrp_dsp_filters::FilterDesign;
/// // 1 kHz low-pass, 960 Hz wide transition, 80 dB down.
/// let fir = FilterDesign::<f32>::design_fir_lowpass_kaiser_method(1_000.0, 48_000.0, 0.02, -80.0)?;
/// assert!(fir.magnitude_for_frequency(1_480.0, 48_000.0) < 1.1e-4);
/// // The elliptic design needs far fewer operations, but its phase is not linear.
/// let iir = FilterDesign::<f32>::design_iir_lowpass_high_order_elliptic_method(
///     1_000.0, 48_000.0, 0.02, -0.1, -80.0)?;
/// assert!(fir.order() > 200 && iir.len() <= 4);
/// # Ok::<(), syrp_dsp_filters::FilterError>(())
/// ```
#[doc(alias = "dsp::FilterDesign")]
#[derive(Debug, Clone, Copy)]
pub struct FilterDesign<T>(PhantomData<T>);

/// The edges of the transition band as fractions of the sample rate.
#[derive(Debug, Clone, Copy)]
struct Edges {
    pass: f64,
    stop: f64,
}

impl Edges {
    fn new(frequency: f64, sample_rate: f64, width: f64) -> Result<Self, FilterError> {
        check_frequency(frequency, sample_rate)?;
        in_range("transition width", width, 0.0, 0.5)?;
        let half = 0.5 * width * sample_rate;
        check_frequency(frequency - half, sample_rate)?;
        check_frequency(frequency + half, sample_rate)?;
        Ok(Self {
            pass: (frequency - half) / sample_rate,
            stop: (frequency + half) / sample_rate,
        })
    }
}

fn check_frequency(frequency: f64, sample_rate: f64) -> Result<(), FilterError> {
    crate::iir::warp(sample_rate, frequency).map(|_| ())
}

/// `value` if it is strictly between `min` and `max`.
fn in_range(name: &'static str, value: f64, min: f64, max: f64) -> Result<f64, FilterError> {
    if value > min && value < max {
        Ok(value)
    } else {
        Err(FilterError::InvalidParameter { name, value })
    }
}

/// The linear gain of an amplitude in decibels, which must be in `-300..0`.
fn gain(name: &'static str, db: f64) -> Result<f64, FilterError> {
    Ok(10.0_f64.powf(in_range(name, db, -300.0, 0.0)? / 20.0))
}

fn check_order(order: usize, min: usize) -> Result<usize, FilterError> {
    if (min..=MAX_ORDER).contains(&order) {
        Ok(order)
    } else {
        Err(FilterError::InvalidParameter {
            name: "order",
            value: order as f64,
        })
    }
}

/// [`FilterDesign::MAX_ORDER`], without a type parameter.
const MAX_ORDER: usize = 16_384;

impl<T: DspFloat> FilterDesign<T> {
    /// The highest order any design returns or accepts, 16,384. The least-squares method
    /// solves a dense system and stops at 2,048, the half-band equiripple method at 4,094.
    ///
    /// ```
    /// use syrp_dsp_core::WindowingMethod::Hann;
    /// use syrp_dsp_filters::FilterDesign;
    /// let order = FilterDesign::<f32>::MAX_ORDER + 1;
    /// let too_long = FilterDesign::<f32>::design_fir_lowpass_window_method(9.0, 99.0, order, Hann, 0.0);
    /// assert!(too_long.is_err());
    /// ```
    pub const MAX_ORDER: usize = MAX_ORDER;
}
