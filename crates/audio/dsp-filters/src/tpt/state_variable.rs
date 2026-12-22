// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The older state-variable interface: [`StateVariableFilter`] and
//! [`StateVariableParameters`].

use std::sync::Arc;

use syrp_dsp_core::{
    DspError, DspFloat, DspProcessor, DspSample, DspSpec, LaneProcessor, ProcessContext,
};

use super::StateVariableTptFilterType;
use super::svf::{Gains, Integrators, run_block};
use crate::error::positive;
use crate::lanes::{process_in_lanes, snap_to_zero};
use crate::{BUTTERWORTH_Q, Coefficients, CoefficientsSource, FilterError};

/// The type and tuning of a [`StateVariableFilter`] (JUCE's
/// `dsp::StateVariableFilter::Parameters`), shared between filters like the coefficients of
/// an [`IirFilter`](crate::IirFilter).
///
/// ```
/// use syrp_dsp_filters::{StateVariableParameters, StateVariableTptFilterType};
/// let mut p = StateVariableParameters::<f32>::default(); // low-pass, 200 Hz at 44.1 kHz
/// p.set_type(StateVariableTptFilterType::HighPass);
/// p.set_cut_off_frequency(48_000.0, 2_000.0, 0.7)?;
/// assert!(p.set_cut_off_frequency(48_000.0, 24_000.0, 0.7).is_err());
/// # Ok::<(), syrp_dsp_filters::FilterError>(())
/// ```
#[doc(alias = "dsp::StateVariableFilter::Parameters")]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StateVariableParameters<T> {
    kind: StateVariableTptFilterType,
    gains: Gains<T>,
}

impl<T: DspFloat> StateVariableParameters<T> {
    /// Parameters for a filter of type `kind` at `frequency` Hz. `resonance` is the Q;
    /// [`BUTTERWORTH_Q`] gives a flat passband.
    ///
    /// # Errors
    /// [`FilterError::FrequencyOutOfRange`] unless `frequency` is strictly between 0 and half
    /// of `sample_rate`; [`FilterError::InvalidParameter`] unless `resonance` is finite and
    /// positive.
    ///
    /// ```
    /// use syrp_dsp_filters::{StateVariableParameters, StateVariableTptFilterType};
    /// let kind = StateVariableTptFilterType::BandPass;
    /// let p = StateVariableParameters::<f64>::new(kind, 48_000.0, 440.0, 8.0)?;
    /// assert_eq!(p.filter_type(), kind);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    pub fn new(
        kind: StateVariableTptFilterType,
        sample_rate: f64,
        frequency: f64,
        resonance: f64,
    ) -> Result<Self, FilterError> {
        let g = crate::iir::warp(sample_rate, frequency)?;
        let damping = 1.0 / positive("resonance", resonance)?;
        let gains = Gains::new(T::from_f64(g), T::from_f64(damping));
        Ok(Self { kind, gains })
    }

    /// Retunes the filter, keeping its type. Nothing changes on error. RT-safe.
    ///
    /// # Errors
    /// As [`new`](Self::new).
    ///
    /// ```
    /// use syrp_dsp_filters::{BUTTERWORTH_Q, StateVariableParameters};
    /// let mut p = StateVariableParameters::<f32>::default();
    /// p.set_cut_off_frequency(44_100.0, 200.0, BUTTERWORTH_Q)?;
    /// assert_eq!(p, StateVariableParameters::default());
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    pub fn set_cut_off_frequency(
        &mut self,
        sample_rate: f64,
        frequency: f64,
        resonance: f64,
    ) -> Result<(), FilterError> {
        *self = Self::new(self.kind, sample_rate, frequency, resonance)?;
        Ok(())
    }

    /// Selects the response. RT-safe.
    ///
    /// ```
    /// use syrp_dsp_filters::{StateVariableParameters, StateVariableTptFilterType};
    /// let mut p = StateVariableParameters::<f32>::default();
    /// p.set_type(StateVariableTptFilterType::BandPass);
    /// assert_eq!(p.filter_type(), StateVariableTptFilterType::BandPass);
    /// ```
    pub fn set_type(&mut self, kind: StateVariableTptFilterType) {
        self.kind = kind;
    }

    /// The response in use.
    ///
    /// ```
    /// use syrp_dsp_filters::{StateVariableParameters, StateVariableTptFilterType};
    /// let p = StateVariableParameters::<f32>::default();
    /// assert_eq!(p.filter_type(), StateVariableTptFilterType::LowPass);
    /// ```
    #[must_use]
    pub fn filter_type(&self) -> StateVariableTptFilterType {
        self.kind
    }

    /// The gains with every lane alike.
    #[inline(always)]
    fn splat<S: DspSample<Element = T>>(&self) -> Gains<S> {
        Gains {
            g: S::splat(self.gains.g),
            damping: S::splat(self.gains.damping),
            h: S::splat(self.gains.h),
        }
    }
}

impl<T: DspFloat> Default for StateVariableParameters<T> {
    /// A 200 Hz low-pass with a flat passband, at 44.1 kHz.
    fn default() -> Self {
        let g = T::from_f64((std::f64::consts::PI * 200.0 / 44_100.0).tan());
        Self {
            kind: StateVariableTptFilterType::LowPass,
            gains: Gains::new(g, T::from_f64(1.0 / BUTTERWORTH_Q)),
        }
    }
}

impl<T> crate::shared::sealed::Sealed for StateVariableParameters<T> {}

impl<T: DspFloat> Coefficients for StateVariableParameters<T> {
    /// Always 2.
    fn state_size(&self) -> usize {
        2
    }
}

impl<T> From<StateVariableParameters<T>> for CoefficientsSource<StateVariableParameters<T>> {
    fn from(parameters: StateVariableParameters<T>) -> Self {
        Self::from(Arc::new(parameters))
    }
}

/// The older state-variable filter (JUCE's `dsp::StateVariableFilter::Filter`): one channel
/// per lane, with [`StateVariableParameters`] shared through a [`CoefficientsSource`].
///
/// It runs the same structure as
/// [`StateVariableTptFilter`](crate::StateVariableTptFilter), which new code should prefer.
/// Channels, swaps, duplication and bypass work as in [`IirFilter`](crate::IirFilter).
///
/// ```
/// use syrp_dsp_filters::{CoefficientsPublisher, StateVariableFilter, StateVariableParameters};
/// let mut publisher = CoefficientsPublisher::new(StateVariableParameters::<f32>::default());
/// let mut f = StateVariableFilter::<f32>::new(publisher.source());
/// let mut p = *publisher.current();
/// p.set_cut_off_frequency(48_000.0, 10_000.0, 0.7)?;
/// publisher.publish(p)?;
/// f.update_parameters(); // `process` does this
/// assert!(f.process_sample(1.0) > 0.2);
/// # Ok::<(), syrp_dsp_filters::FilterError>(())
/// ```
#[doc(alias = "dsp::StateVariableFilter::Filter")]
#[derive(Debug)]
pub struct StateVariableFilter<S: DspSample<Element: DspFloat>> {
    parameters: CoefficientsSource<StateVariableParameters<S::Element>>,
    state: Integrators<S>,
}

impl<S: DspSample<Element: DspFloat>> StateVariableFilter<S> {
    /// A filter running `parameters`: a [`StateVariableParameters`], an [`Arc`] of one, or a
    /// publisher's [`CoefficientsSource`].
    ///
    /// ```
    /// use syrp_dsp_filters::{StateVariableFilter, StateVariableParameters};
    /// let f = StateVariableFilter::<f32>::new(StateVariableParameters::default());
    /// assert_eq!(f.parameters(), &StateVariableParameters::default());
    /// ```
    #[must_use]
    pub fn new(
        parameters: impl Into<CoefficientsSource<StateVariableParameters<S::Element>>>,
    ) -> Self {
        Self {
            parameters: parameters.into(),
            state: Integrators::zero(),
        }
    }

    /// The parameters in use.
    ///
    /// ```
    /// use syrp_dsp_filters::{StateVariableFilter, StateVariableTptFilterType};
    /// let f = StateVariableFilter::<f64>::default();
    /// assert_eq!(f.parameters().filter_type(), StateVariableTptFilterType::LowPass);
    /// ```
    #[must_use]
    pub fn parameters(&self) -> &StateVariableParameters<S::Element> {
        self.parameters.current()
    }

    /// Switches to the newest published parameters, which `process` does by itself. RT-safe.
    ///
    /// ```
    /// syrp_dsp_filters::StateVariableFilter::<f32>::default().update_parameters();
    /// ```
    pub fn update_parameters(&mut self) {
        self.parameters.latest();
    }

    /// Filters one sample per lane. RT-safe. It does not pick up published parameters; see
    /// [`update_parameters`](Self::update_parameters).
    ///
    /// ```
    /// let mut f = syrp_dsp_filters::StateVariableFilter::<f32>::default();
    /// assert!(f.process_sample(1.0) > 0.0);
    /// ```
    #[inline]
    pub fn process_sample(&mut self, x: S) -> S {
        let p = self.parameters.current();
        p.kind.pick(self.state.step(&p.splat(), x))
    }

    /// Sets state variables that have decayed below 1e-20 to zero, which `process` does after
    /// every block. RT-safe.
    ///
    /// ```
    /// syrp_dsp_filters::StateVariableFilter::<f32>::default().snap_to_zero();
    /// ```
    #[doc(alias = "snapToZero")]
    pub fn snap_to_zero(&mut self) {
        snap_to_zero(&mut self.state.0);
    }
}

impl<S: DspSample<Element: DspFloat>> Default for StateVariableFilter<S> {
    /// A filter with the default parameters.
    fn default() -> Self {
        Self::new(StateVariableParameters::default())
    }
}

impl<S: DspSample<Element: DspFloat>> DspProcessor<S> for StateVariableFilter<S> {
    fn prepare(&mut self, _: &DspSpec) -> Result<(), DspError> {
        DspProcessor::reset(self);
        Ok(())
    }

    fn reset(&mut self) {
        self.state = Integrators::zero();
    }

    fn process(&mut self, ctx: &mut ProcessContext<'_, S>) {
        let bypassed = ctx.is_bypassed();
        let p = *self.parameters.latest();
        process_in_lanes(ctx, |samples| {
            run_block(&mut self.state, &p.splat(), p.kind, samples, bypassed);
        });
    }
}

/// In a duplicator the shared state supplies the parameters; the filter's own are not used.
impl<S: DspSample<Element: DspFloat>>
    LaneProcessor<CoefficientsSource<StateVariableParameters<S::Element>>>
    for StateVariableFilter<S>
{
    type Lanes = S;

    fn prepare(
        &mut self,
        _: &DspSpec,
        _: &CoefficientsSource<StateVariableParameters<S::Element>>,
    ) -> Result<(), DspError> {
        self.state = Integrators::zero();
        Ok(())
    }

    fn reset(&mut self) {
        self.state = Integrators::zero();
    }

    fn process_lanes(
        &mut self,
        state: &CoefficientsSource<StateVariableParameters<S::Element>>,
        samples: &mut [S],
        bypassed: bool,
    ) {
        let p = state.current();
        run_block(&mut self.state, &p.splat(), p.kind, samples, bypassed);
    }
}
