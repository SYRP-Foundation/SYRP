// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The linear-phase FIR methods. Frequencies are fractions of the sample rate.

use std::f64::consts::{PI, TAU};

use syrp_dsp_core::{DspFloat, Matrix, WindowingFunction, WindowingMethod};

use super::equiripple::equiripple;
use super::{Edges, FilterDesign, check_frequency, check_order, gain};
use crate::error::{positive, vec_with_capacity};
use crate::{FilterError, FirCoefficients};

/// The highest order of the least-squares method, whose cost grows with the cube.
const MAX_LEAST_SQUARES_ORDER: usize = 2_048;

/// The linear-phase FIR designs.
impl<T: DspFloat> FilterDesign<T> {
    /// The window method: the ideal low-pass response with its -6 dB point at `frequency`,
    /// cut to `order + 1` taps by `window`. `beta` is only used by
    /// [`WindowingMethod::Kaiser`]. The window sets the attenuation, the order the
    /// transition width.
    ///
    /// # Errors
    /// See the type's documentation; `order` must be at least 1.
    ///
    /// ```
    /// use syrp_dsp_core::WindowingMethod;
    /// use syrp_dsp_filters::FilterDesign;
    /// let c = FilterDesign::<f64>::design_fir_lowpass_window_method(
    ///     6_000.0, 48_000.0, 64, WindowingMethod::Hamming, 0.0)?;
    /// assert_eq!(c.order(), 64);
    /// assert!((c.magnitude_for_frequency(6_000.0, 48_000.0) - 0.5).abs() < 1e-3);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "designFIRLowpassWindowMethod")]
    pub fn design_fir_lowpass_window_method(
        frequency: f64,
        sample_rate: f64,
        order: usize,
        window: WindowingMethod,
        beta: f64,
    ) -> Result<FirCoefficients<T>, FilterError> {
        check_frequency(frequency, sample_rate)?;
        windowed(
            frequency / sample_rate,
            check_order(order, 1)?,
            window,
            beta,
        )
    }

    /// The window method with a Kaiser window whose length and shape Kaiser's formulas choose:
    /// `transition_width` wide (0 to 0.5 of the sample rate), with a stopband gain and a
    /// passband deviation from 1 of `amplitude_db`. The formulas are fits: the result can miss
    /// the amplitude by up to 1 dB.
    ///
    /// # Errors
    /// See the type's documentation.
    ///
    /// ```
    /// let c = syrp_dsp_filters::FilterDesign::<f64>::design_fir_lowpass_kaiser_method(
    ///     6_000.0, 48_000.0, 0.05, -60.0)?;
    /// assert!(c.magnitude_for_frequency(7_200.0, 48_000.0) < 1.05e-3);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "designFIRLowpassKaiserMethod")]
    pub fn design_fir_lowpass_kaiser_method(
        frequency: f64,
        sample_rate: f64,
        transition_width: f64,
        amplitude_db: f64,
    ) -> Result<FirCoefficients<T>, FilterError> {
        Edges::new(frequency, sample_rate, transition_width)?;
        gain("amplitude", amplitude_db)?;
        let (order, beta) = kaiser_parameters(transition_width, -amplitude_db);
        let order = check_order(order, 1)?;
        windowed(
            frequency / sample_rate,
            order,
            WindowingMethod::Kaiser,
            beta,
        )
    }

    /// The transition method: the ideal low-pass whose response falls from 1 to 0 across the
    /// transition band along a spline of order `spline`, cut to `order + 1` taps without a
    /// window. A higher spline order is smoother and needs fewer taps for the same
    /// attenuation far from the band, but is steeper at `frequency`. Whole numbers give true
    /// splines: 1 is a straight line.
    ///
    /// # Errors
    /// See the type's documentation; `order` must be at least 1 and `spline` finite and
    /// positive.
    ///
    /// ```
    /// let c = syrp_dsp_filters::FilterDesign::<f64>::design_fir_lowpass_transition_method(
    ///     6_000.0, 48_000.0, 100, 0.1, 2.0)?;
    /// assert!((c.magnitude_for_frequency(6_000.0, 48_000.0) - 0.5).abs() < 1e-3);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "designFIRLowpassTransitionMethod")]
    pub fn design_fir_lowpass_transition_method(
        frequency: f64,
        sample_rate: f64,
        order: usize,
        transition_width: f64,
        spline: f64,
    ) -> Result<FirCoefficients<T>, FilterError> {
        Edges::new(frequency, sample_rate, transition_width)?;
        let spline = positive("spline order", spline)?;
        let order = check_order(order, 1)?;
        transition(frequency / sample_rate, order, transition_width, spline)
    }

    /// The least-squares method: the `order + 1` taps with the smallest total squared error
    /// over the passband and the stopband, the stopband's counted `stopband_weight` times.
    /// The transition band is left free.
    ///
    /// # Errors
    /// See the type's documentation; `order` must be in `1..=2048` and `stopband_weight`
    /// finite and positive.
    ///
    /// ```
    /// let c = syrp_dsp_filters::FilterDesign::<f64>::design_fir_lowpass_least_squares_method(
    ///     6_000.0, 48_000.0, 60, 0.05, 10.0)?;
    /// assert!(c.magnitude_for_frequency(8_000.0, 48_000.0) < 1e-3);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "designFIRLowpassLeastSquaresMethod")]
    pub fn design_fir_lowpass_least_squares_method(
        frequency: f64,
        sample_rate: f64,
        order: usize,
        transition_width: f64,
        stopband_weight: f64,
    ) -> Result<FirCoefficients<T>, FilterError> {
        let edges = Edges::new(frequency, sample_rate, transition_width)?;
        let weight = positive("stopband weight", stopband_weight)?;
        least_squares(edges, order, weight)
    }

    /// The shortest half-band low-pass (centred on a quarter of the sample rate) whose error
    /// has equal ripples of at most `amplitude_db` in both bands. Every second tap except the
    /// middle one is exactly zero, and the order is `4k - 2`.
    ///
    /// # Errors
    /// See the type's documentation.
    ///
    /// ```
    /// let c = syrp_dsp_filters::FilterDesign::<f64>::design_fir_lowpass_half_band_equiripple_method(
    ///     0.1, -70.0)?;
    /// let middle = c.order() / 2;
    /// assert_eq!((c.taps()[middle], c.taps()[middle + 2]), (0.5, 0.0));
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "designFIRLowpassHalfBandEquirippleMethod")]
    pub fn design_fir_lowpass_half_band_equiripple_method(
        transition_width: f64,
        amplitude_db: f64,
    ) -> Result<FirCoefficients<T>, FilterError> {
        let edges = Edges::new(0.25, 1.0, transition_width)?;
        equiripple(edges, gain("amplitude", amplitude_db)?)
    }
}

/// `sin(πx) / (πx)`.
fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        1.0
    } else {
        (PI * x).sin() / (PI * x)
    }
}

/// `order + 1` taps, `value(m)` at distance `m` from the middle: symmetric by construction.
pub(super) fn symmetric<T: DspFloat>(
    order: usize,
    mut value: impl FnMut(usize, f64) -> f64,
) -> Result<FirCoefficients<T>, FilterError> {
    let mut taps = vec_with_capacity("FIR taps", order + 1)?;
    taps.resize(order + 1, T::zero());
    for i in 0..=order / 2 {
        let tap = T::from_f64(value(i, order as f64 / 2.0 - i as f64));
        taps[i] = tap;
        taps[order - i] = tap;
    }
    FirCoefficients::from_vec(taps)
}

/// The impulse response of the ideal low-pass at `cutoff`, `m` samples from the middle.
fn ideal(cutoff: f64, m: f64) -> f64 {
    2.0 * cutoff * sinc(2.0 * cutoff * m)
}

fn windowed<T: DspFloat>(
    cutoff: f64,
    order: usize,
    method: WindowingMethod,
    beta: f64,
) -> Result<FirCoefficients<T>, FilterError> {
    let mut table = vec_with_capacity("window table", order + 1)?;
    table.resize(order + 1, 0.0);
    WindowingFunction::<f64>::fill_windowing_tables_into(&mut table, method, false, beta);
    symmetric(order, |i, m| table[i] * ideal(cutoff, m))
}

/// Kaiser's estimates of the order and `beta` for a transition of `width` and a ripple of
/// `attenuation` dB below 1 (J. F. Kaiser, 1974; Oppenheim and Schafer, section 7.5).
fn kaiser_parameters(width: f64, attenuation: f64) -> (usize, f64) {
    let a = attenuation;
    let beta = if a > 50.0 {
        0.1102 * (a - 8.7)
    } else if a > 21.0 {
        0.5842 * (a - 21.0).powf(0.4) + 0.078_86 * (a - 21.0)
    } else {
        0.0
    };
    // Below 21 dB the window is rectangular, and its transition width no longer shrinks.
    let order = (a.max(21.0) - 7.95) / (2.285 * TAU * width);
    (order.ceil() as usize, beta)
}

/// Multiplying the ideal response by `sinc(width m / p)^p` convolves the brick wall with a
/// `p`-fold box of total width `width` (Parks and Burrus, *Digital Filter Design*).
fn transition<T: DspFloat>(
    cutoff: f64,
    order: usize,
    width: f64,
    spline: f64,
) -> Result<FirCoefficients<T>, FilterError> {
    symmetric(order, |_, m| {
        let s = sinc(width * m / spline);
        // A negative base has a power only for the whole orders, which are the true splines.
        let base = if spline.fract() == 0.0 { s } else { s.abs() };
        ideal(cutoff, m) * base.powf(spline)
    })
}

/// Minimises `∫ (A - 1)² over the passband + weight ∫ A² over the stopband`, where the
/// amplitude is `A(ω) = Σ c[k] cos((k + o) ω)`, with `o` 0 for even orders and 1/2 for odd.
fn least_squares<T: DspFloat>(
    edges: Edges,
    order: usize,
    weight: f64,
) -> Result<FirCoefficients<T>, FilterError> {
    let order = check_order(order, 1)?;
    if order > MAX_LEAST_SQUARES_ORDER {
        check_order(usize::MAX, 1)?;
    }
    let offset = if order.is_multiple_of(2) { 0.0 } else { 0.5 };
    let n = order / 2 + 1;
    let (wp, ws) = (TAU * edges.pass, TAU * edges.stop);
    // `∫ cos(mω)` over both bands, weighted.
    let q = |m: f64| {
        if m == 0.0 {
            wp + weight * (PI - ws)
        } else {
            ((wp * m).sin() + weight * ((PI * m).sin() - (ws * m).sin())) / m
        }
    };
    let mut normal = vec_with_capacity("least-squares system", n * n)?;
    let mut rhs = vec_with_capacity("least-squares system", n)?;
    for i in 0..n {
        let k = i as f64 + offset;
        for j in 0..n {
            let l = j as f64 + offset;
            normal.push(0.5 * (q(k - l) + q(k + l)));
        }
        // The transition band is unconstrained, so for long filters some combinations of
        // cosines cost almost nothing. A tiny ridge keeps rounding errors out of them.
        normal[i * n + i] += 1e-13 * q(0.0);
        rhs.push(if k == 0.0 { wp } else { (wp * k).sin() / k });
    }
    let failed = |_| FilterError::CannotAllocate {
        what: "least-squares system",
        len: n * n,
    };
    let normal = Matrix::from_row_major(n, n, &normal).map_err(failed)?;
    let mut solution = Matrix::from_row_major(n, 1, &rhs).map_err(failed)?;
    if !normal.solve(&mut solution) {
        return Err(FilterError::InvalidParameter {
            name: "transition width",
            value: edges.stop - edges.pass,
        });
    }
    symmetric(order, |_, m| {
        let c = solution[((m - offset) as usize, 0)];
        if m == 0.0 { c } else { 0.5 * c }
    })
}
