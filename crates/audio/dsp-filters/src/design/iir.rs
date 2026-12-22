// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The classical IIR approximations as cascades of second-order sections.
//!
//! Poles and zeros are placed on the pre-warped analogue axis, where digital frequency `f`
//! sits at `Ω = tan(πf)`. The elliptic design follows S. J. Orfanidis, *Lecture Notes on
//! Elliptic Filter Design* (2006).

use std::f64::consts::PI;

use syrp_dsp_core::special::{asne, cde, elliptic_integral_k, sne};
use syrp_dsp_core::{Complex, DspFloat};

use super::polyphase::polyphase_allpass;
use super::{Edges, FilterDesign, PolyphaseAllpass, check_order, gain};
use crate::error::vec_with_capacity;
use crate::iir::{first_order, second_order, warp};
use crate::{FilterError, IirCoefficients};

type C = Complex<f64>;

/// The high-order IIR designs, as cascades of second-order sections.
impl<T: DspFloat> FilterDesign<T> {
    /// A Butterworth low-pass of the given order, -3 dB at `frequency`: maximally flat, no
    /// ripple.
    ///
    /// # Errors
    /// See the type's documentation; `order` must be at least 1.
    ///
    /// ```
    /// let sections = syrp_dsp_filters::FilterDesign::<f64>
    ///     ::design_iir_lowpass_high_order_butterworth_method(1_000.0, 48_000.0, 5)?;
    /// assert_eq!(sections.iter().map(|s| s.order()).collect::<Vec<_>>(), [1, 2, 2]);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "designIIRLowpassHighOrderButterworthMethod")]
    pub fn design_iir_lowpass_high_order_butterworth_method(
        frequency: f64,
        sample_rate: f64,
        order: usize,
    ) -> Result<Vec<IirCoefficients<T>>, FilterError> {
        let corner = warp(sample_rate, frequency)?;
        butterworth(corner, check_order(order, 1)?)
    }

    /// A Butterworth high-pass of the given order, -3 dB at `frequency`: maximally flat, no
    /// ripple, unit gain at Nyquist.
    ///
    /// # Errors
    /// See the type's documentation; `order` must be at least 1.
    ///
    /// ```
    /// let sections = syrp_dsp_filters::FilterDesign::<f64>
    ///     ::design_iir_highpass_high_order_butterworth_method(1_000.0, 48_000.0, 4)?;
    /// let gain = |f| sections.iter().map(|s| s.magnitude_for_frequency(f, 48_000.0)).product::<f64>();
    /// assert!(gain(100.0) < 1.01e-4 && gain(10_000.0) > 0.999);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "designIIRHighpassHighOrderButterworthMethod")]
    pub fn design_iir_highpass_high_order_butterworth_method(
        frequency: f64,
        sample_rate: f64,
        order: usize,
    ) -> Result<Vec<IirCoefficients<T>>, FilterError> {
        let corner = warp(sample_rate, frequency)?;
        let order = check_order(order, 1)?;
        // The low-pass prototype with `s` replaced by `1 / s`: the same poles (they lie on
        // the unit circle), and all zeros at DC.
        let mut sections = vec_with_capacity("filter sections", order.div_ceil(2))?;
        if order % 2 == 1 {
            let c = first_order(corner, [0.0, 1.0], [1.0, 1.0]);
            sections.push(IirCoefficients::from_array(&c)?);
        }
        for i in (1..=order / 2).rev() {
            let angle = PI * (2 * i - 1) as f64 / (2 * order) as f64;
            let c = second_order(corner, [0.0, 0.0, 1.0], [1.0, 2.0 * angle.sin(), 1.0]);
            sections.push(IirCoefficients::from_array(&c)?);
        }
        Ok(sections)
    }

    /// The lowest-order Butterworth low-pass whose gain is at least `passband_db` up to the
    /// passband edge and at most `stopband_db` from the stopband edge on. The passband edge is
    /// met exactly.
    ///
    /// # Errors
    /// See the type's documentation; `stopband_db` must be below `passband_db`.
    ///
    /// ```
    /// let sections = syrp_dsp_filters::FilterDesign::<f64>
    ///     ::design_iir_lowpass_high_order_butterworth_method_for_bands(1_000.0, 48_000.0, 0.01, -1.0, -60.0)?;
    /// let gain: f64 = sections.iter().map(|s| s.magnitude_for_frequency(1_240.0, 48_000.0)).product();
    /// assert!(gain <= 1.0001e-3);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "designIIRLowpassHighOrderButterworthMethod")]
    pub fn design_iir_lowpass_high_order_butterworth_method_for_bands(
        frequency: f64,
        sample_rate: f64,
        transition_width: f64,
        passband_db: f64,
        stopband_db: f64,
    ) -> Result<Vec<IirCoefficients<T>>, FilterError> {
        let edges = Edges::new(frequency, sample_rate, transition_width)?;
        for_bands(Kind::Butterworth, edges, passband_db, stopband_db)
    }

    /// The lowest-order Chebyshev type I low-pass for the specification: equal ripples between
    /// `passband_db` and 0 dB in the passband, falling steadily after it. The passband edge is met
    /// exactly.
    ///
    /// # Errors
    /// See the type's documentation; `stopband_db` must be below `passband_db`.
    ///
    /// ```
    /// let sections = syrp_dsp_filters::FilterDesign::<f64>
    ///     ::design_iir_lowpass_high_order_chebyshev1_method(1_000.0, 48_000.0, 0.01, -1.0, -60.0)?;
    /// let gain: f64 = sections.iter().map(|s| s.magnitude_for_frequency(1_240.0, 48_000.0)).product();
    /// assert!(gain <= 1.0001e-3);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "designIIRLowpassHighOrderChebyshev1Method")]
    pub fn design_iir_lowpass_high_order_chebyshev1_method(
        frequency: f64,
        sample_rate: f64,
        transition_width: f64,
        passband_db: f64,
        stopband_db: f64,
    ) -> Result<Vec<IirCoefficients<T>>, FilterError> {
        let edges = Edges::new(frequency, sample_rate, transition_width)?;
        for_bands(Kind::Chebyshev1, edges, passband_db, stopband_db)
    }

    /// The lowest-order Chebyshev type II low-pass for the specification: a passband that falls
    /// steadily, and equal ripples up to `stopband_db` in the stopband, whose edge is met exactly.
    ///
    /// # Errors
    /// See the type's documentation; `stopband_db` must be below `passband_db`.
    ///
    /// ```
    /// let sections = syrp_dsp_filters::FilterDesign::<f64>
    ///     ::design_iir_lowpass_high_order_chebyshev2_method(1_000.0, 48_000.0, 0.01, -1.0, -60.0)?;
    /// let gain: f64 = sections.iter().map(|s| s.magnitude_for_frequency(1_240.0, 48_000.0)).product();
    /// assert!(gain <= 1.0001e-3);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "designIIRLowpassHighOrderChebyshev2Method")]
    pub fn design_iir_lowpass_high_order_chebyshev2_method(
        frequency: f64,
        sample_rate: f64,
        transition_width: f64,
        passband_db: f64,
        stopband_db: f64,
    ) -> Result<Vec<IirCoefficients<T>>, FilterError> {
        let edges = Edges::new(frequency, sample_rate, transition_width)?;
        for_bands(Kind::Chebyshev2, edges, passband_db, stopband_db)
    }

    /// The lowest-order elliptic (Cauer) low-pass for the specification: equal ripples in both
    /// bands, and the lowest order of all the IIR designs. Both edges and `passband_db` are met
    /// exactly; the stopband gain comes out at or below `stopband_db`.
    ///
    /// # Errors
    /// See the type's documentation; `stopband_db` must be below `passband_db`.
    ///
    /// ```
    /// let sections = syrp_dsp_filters::FilterDesign::<f64>
    ///     ::design_iir_lowpass_high_order_elliptic_method(1_000.0, 48_000.0, 0.01, -1.0, -60.0)?;
    /// let gain: f64 = sections.iter().map(|s| s.magnitude_for_frequency(1_240.0, 48_000.0)).product();
    /// assert!(gain <= 1.0001e-3);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "designIIRLowpassHighOrderEllipticMethod")]
    pub fn design_iir_lowpass_high_order_elliptic_method(
        frequency: f64,
        sample_rate: f64,
        transition_width: f64,
        passband_db: f64,
        stopband_db: f64,
    ) -> Result<Vec<IirCoefficients<T>>, FilterError> {
        let edges = Edges::new(frequency, sample_rate, transition_width)?;
        for_bands(Kind::Elliptic, edges, passband_db, stopband_db)
    }

    /// A half-band low-pass (centred on a quarter of the sample rate) made of two all-pass
    /// branches, the cheapest recursive half-band filter there is. The stopband gain is at
    /// most `stopband_db`; the passband is far flatter still. The phase is not linear.
    ///
    /// # Errors
    /// See the type's documentation.
    ///
    /// ```
    /// let s = syrp_dsp_filters::FilterDesign::<f64>
    ///     ::design_iir_lowpass_half_band_polyphase_allpass_method(0.05, -80.0)?;
    /// assert!(s.magnitude_for_frequency(14_400.0, 48_000.0) <= 1.0001e-4);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "designIIRLowpassHalfBandPolyphaseAllpassMethod")]
    pub fn design_iir_lowpass_half_band_polyphase_allpass_method(
        transition_width: f64,
        stopband_db: f64,
    ) -> Result<PolyphaseAllpass<T>, FilterError> {
        let edges = Edges::new(0.25, 1.0, transition_width)?;
        polyphase_allpass(edges, gain("stopband amplitude", stopband_db)?)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Butterworth,
    Chebyshev1,
    Chebyshev2,
    Elliptic,
}

/// Collects sections; each has unit gain at DC.
struct Cascade<T> {
    sections: Vec<IirCoefficients<T>>,
}

impl<T: DspFloat> Cascade<T> {
    fn new(order: usize) -> Result<Self, FilterError> {
        let sections = vec_with_capacity("filter sections", order.div_ceil(2))?;
        Ok(Self { sections })
    }

    /// A real pole at `-pole`.
    fn push_real(&mut self, pole: f64) -> Result<(), FilterError> {
        let c = first_order(1.0, [1.0, 0.0], [1.0, 1.0 / pole]);
        self.sections.push(IirCoefficients::from_array(&c)?);
        Ok(())
    }

    /// A conjugate pair of poles, with zeros at `±j zero` if there are any; `dc_gain` is
    /// the section's gain at DC.
    fn push_pair(&mut self, pole: C, zero: Option<f64>, dc_gain: f64) -> Result<(), FilterError> {
        let inverse = pole.inv();
        let b2 = zero.map_or(0.0, |z| dc_gain / (z * z));
        let c = second_order(
            1.0,
            [dc_gain, 0.0, b2],
            [1.0, -2.0 * inverse.re, inverse.norm_sqr()],
        );
        self.sections.push(IirCoefficients::from_array(&c)?);
        Ok(())
    }
}

fn butterworth<T: DspFloat>(
    corner: f64,
    order: usize,
) -> Result<Vec<IirCoefficients<T>>, FilterError> {
    let mut cascade = Cascade::new(order)?;
    if order % 2 == 1 {
        cascade.push_real(corner)?;
    }
    for i in (1..=order / 2).rev() {
        let angle = PI * (2 * i - 1) as f64 / (2 * order) as f64;
        let pole = C::new(-angle.sin(), angle.cos()) * corner;
        cascade.push_pair(pole, None, 1.0)?;
    }
    Ok(cascade.sections)
}

/// The lowest-order filter of `kind` with gain `>= passband_db` in the passband and
/// `<= stopband_db` in the stopband.
fn for_bands<T: DspFloat>(
    kind: Kind,
    edges: Edges,
    passband_db: f64,
    stopband_db: f64,
) -> Result<Vec<IirCoefficients<T>>, FilterError> {
    let gp = gain("passband amplitude", passband_db)?;
    let gs = gain("stopband amplitude", stopband_db)?;
    if gs >= gp {
        return Err(FilterError::InvalidParameter {
            name: "stopband amplitude",
            value: stopband_db,
        });
    }
    // `|H|² = 1 / (1 + e² F(Ω)²)`: `ep` at the passband edge, `es` at the stopband edge.
    let ep = (1.0 / (gp * gp) - 1.0).sqrt();
    let es = (1.0 / (gs * gs) - 1.0).sqrt();
    let (wp, ws) = ((PI * edges.pass).tan(), (PI * edges.stop).tan());
    let (k, k1) = (wp / ws, ep / es);
    let exact = match kind {
        Kind::Butterworth => k1.ln() / k.ln(),
        Kind::Chebyshev1 | Kind::Chebyshev2 => (1.0 / k1).acosh() / (1.0 / k).acosh(),
        Kind::Elliptic => {
            let ((quarter, quarter_c), (quarter1, quarter1_c)) =
                (elliptic_integral_k(k), elliptic_integral_k(k1));
            quarter1_c * quarter / (quarter1 * quarter_c)
        }
    };
    // Rounding must not turn an exact fit into one order more.
    let order = check_order((exact - 1e-9).ceil().max(1.0) as usize, 1)?;
    let n = order as f64;
    if kind == Kind::Butterworth {
        return butterworth(wp * ep.powf(-1.0 / n), order);
    }
    let mut cascade = Cascade::new(order)?;
    // Low-Q sections come first: `i = 1` is the pair next to the imaginary axis.
    let pairs = (1..=order / 2).rev();
    // An even-order equiripple passband starts at the bottom of a ripple.
    let dc = |i: usize| if i == 1 && order % 2 == 0 { gp } else { 1.0 };
    let angle = |i: usize| PI * (2 * i - 1) as f64 / (2.0 * n);
    match kind {
        Kind::Butterworth | Kind::Chebyshev1 => {
            let (sinh, cosh) = {
                let v = (1.0 / ep).asinh() / n;
                (v.sinh(), v.cosh())
            };
            if order % 2 == 1 {
                cascade.push_real(wp * sinh)?;
            }
            for i in pairs {
                let (sin, cos) = angle(i).sin_cos();
                cascade.push_pair(C::new(-sinh * sin, cosh * cos) * wp, None, dc(i))?;
            }
        }
        Kind::Chebyshev2 => {
            let v = es.asinh() / n;
            let (sinh, cosh) = (v.sinh(), v.cosh());
            if order % 2 == 1 {
                cascade.push_real(ws / sinh)?;
            }
            for i in pairs {
                let (sin, cos) = angle(i).sin_cos();
                let pole = C::new(-sinh * sin, cosh * cos).inv() * ws;
                cascade.push_pair(pole, Some(ws / cos), 1.0)?;
            }
        }
        Kind::Elliptic => {
            let u = |i: usize| (2 * i - 1) as f64 / n;
            // The degree equation gives the `k1` that this order and `k` really reach, which
            // is at most the one asked for.
            let sn4: f64 = (1..=order / 2)
                .map(|i| sne(C::new(u(i), 0.0), k).re.powi(4))
                .product();
            let k1 = k.powf(n) * sn4;
            let v = (C::new(0.0, -1.0) * asne(C::new(0.0, 1.0 / ep), k1)).re / n;
            if order % 2 == 1 {
                let pole = C::new(0.0, 1.0) * sne(C::new(0.0, v), k);
                cascade.push_real(-pole.re * wp)?;
            }
            for i in pairs {
                let zero = wp / (k * cde(C::new(u(i), 0.0), k).re);
                let pole = C::new(0.0, 1.0) * cde(C::new(u(i), -v), k) * wp;
                cascade.push_pair(pole, Some(zero), dc(i))?;
            }
        }
    }
    Ok(cascade.sections)
}
