// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`FirFilter`], the direct-form runner.

use syrp_dsp_core::{
    DspError, DspFloat, DspProcessor, DspSample, DspSpec, LaneProcessor, ProcessContext,
};
use syrp_simd::{Level, dispatch};

use super::FirCoefficients;
use crate::error::vec_with_capacity;
use crate::lanes::process_in_lanes;
use crate::{CoefficientsSource, FilterError};

/// Partial sums the dot product keeps, so that it vectorises for one-lane samples too.
const SUMS: usize = 8;

/// A direct-form FIR filter with a circular history (JUCE's `dsp::FIR::Filter`).
///
/// It is a mono filter per lane of `S`, like [`IirFilter`](crate::IirFilter): each lane gives
/// exactly the samples `FirFilter<f32>` gives, and a
/// [`ProcessorDuplicator`](syrp_dsp_core::ProcessorDuplicator) whose state is the
/// [`CoefficientsSource`] runs any number of channels. The cost is one multiply-add per tap
/// and frame; long filters are cheaper as FFT convolution.
///
/// # Real-time safety
/// The history is allocated for the source's
/// [`max_state_size`](CoefficientsSource::max_state_size) when the filter is built or given
/// new coefficients, so swaps through a
/// [`CoefficientsPublisher`](crate::CoefficientsPublisher) never allocate. A swap keeps the
/// history. While bypassed the filter outputs its input and keeps its history running.
///
/// As with [`IirFilter`](crate::IirFilter), channels beyond `S::LANES` are not filtered.
///
/// ```
/// use syrp_audio_api::AudioBlockMut;
/// use syrp_dsp_core::{DspProcessor, ProcessContext};
/// use syrp_dsp_filters::{FirCoefficients, FirFilter};
/// let mut filter = FirFilter::<f32>::new(FirCoefficients::new(&[0.5, 0.25, 0.25])?)?;
/// let mut data = [1.0, 0.0, 0.0, 0.0];
/// filter.process(&mut ProcessContext::replacing(AudioBlockMut::new(&mut data, 1, 4, 4)?));
/// assert_eq!(data, [0.5, 0.25, 0.25, 0.0]); // the impulse response is the taps
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[doc(alias = "dsp::FIR::Filter")]
pub struct FirFilter<S: DspSample<Element: DspFloat>> {
    coefficients: CoefficientsSource<FirCoefficients<S::Element>>,
    history: History<S>,
}

/// The last inputs, newest first from `pos`, stored twice so that a window never wraps.
#[derive(Debug)]
struct History<S> {
    /// `2 * capacity` samples; `x[i] == x[i + capacity]`.
    x: Vec<S>,
    capacity: usize,
    pos: usize,
}

impl<S: DspSample<Element: DspFloat>> History<S> {
    fn new(capacity: usize) -> Result<Self, FilterError> {
        let len = capacity.saturating_mul(2);
        let mut x = vec_with_capacity("FIR history", len)?;
        x.resize(len, S::zero());
        Ok(Self {
            x,
            capacity,
            pos: 0,
        })
    }

    fn clear(&mut self) {
        self.x.fill(S::zero());
        self.pos = 0;
    }

    /// Filters `samples` in place. When `bypassed`, only the history changes.
    #[inline(always)]
    fn run(&mut self, taps: &[S::Element], samples: &mut [S], bypassed: bool) {
        for sample in samples {
            self.pos = self.pos.checked_sub(1).unwrap_or(self.capacity - 1);
            self.x[self.pos] = *sample;
            self.x[self.pos + self.capacity] = *sample;
            if !bypassed {
                *sample = dot(taps, &self.x[self.pos..self.pos + taps.len()]);
            }
        }
    }

    /// One block: `run` compiled for the CPU's SIMD level.
    #[inline(always)]
    fn run_block(&mut self, taps: &[S::Element], samples: &mut [S], bypassed: bool) {
        dispatch!(Level::detect(), _simd => self.run(taps, samples, bypassed),
            scalar => self.run(taps, samples, bypassed));
    }
}

/// `Σ taps[i] * x[i]`, summed in the same order whatever the lane count.
#[inline(always)]
fn dot<S: DspSample>(taps: &[S::Element], x: &[S]) -> S {
    let mut sums = [S::zero(); SUMS];
    let (taps, taps_rest) = taps.as_chunks::<SUMS>();
    let (x, x_rest) = x.as_chunks::<SUMS>();
    for (h, x) in taps.iter().zip(x) {
        for i in 0..SUMS {
            sums[i] += x[i] * S::splat(h[i]);
        }
    }
    for (sum, (&h, &x)) in sums.iter_mut().zip(taps_rest.iter().zip(x_rest)) {
        *sum += x * S::splat(h);
    }
    let [a, b, c, d, e, f, g, h] = sums;
    ((a + b) + (c + d)) + ((e + f) + (g + h))
}

impl<S: DspSample<Element: DspFloat>> FirFilter<S> {
    /// A filter running `coefficients`: a [`FirCoefficients`], an [`Arc`](std::sync::Arc) of
    /// one, or a publisher's [`CoefficientsSource`]. Allocates the history.
    ///
    /// # Errors
    /// [`FilterError::CannotAllocate`] if the history cannot be allocated.
    ///
    /// ```
    /// use syrp_dsp_filters::{CoefficientsPublisher, FirCoefficients, FirFilter};
    /// // Up to 64 taps may be published while the filter runs.
    /// let mut p = CoefficientsPublisher::with_max_state_size(FirCoefficients::<f32>::default(), 64);
    /// let mut filter = FirFilter::<f32>::new(p.source())?;
    /// p.publish(FirCoefficients::new(&[0.0; 64])?)?;
    /// filter.update_coefficients();
    /// assert_eq!(filter.coefficients().order(), 63);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    pub fn new(
        coefficients: impl Into<CoefficientsSource<FirCoefficients<S::Element>>>,
    ) -> Result<Self, FilterError> {
        let coefficients = coefficients.into();
        Ok(Self {
            history: History::new(coefficients.max_state_size())?,
            coefficients,
        })
    }

    /// The coefficients in use.
    ///
    /// ```
    /// use syrp_dsp_filters::{FirCoefficients, FirFilter};
    /// assert_eq!(FirFilter::<f64>::default().coefficients(), &FirCoefficients::default());
    /// ```
    #[must_use]
    pub fn coefficients(&self) -> &FirCoefficients<S::Element> {
        self.coefficients.current()
    }

    /// Replaces the coefficients and hands back the previous source. If the new source needs
    /// a longer history than the filter has, a new, silent one is allocated; otherwise the
    /// history is kept and the call is RT-safe, as long as the returned source is dropped
    /// elsewhere.
    ///
    /// # Errors
    /// [`FilterError::CannotAllocate`] if a longer history cannot be allocated. The filter is
    /// unchanged then.
    ///
    /// ```
    /// use syrp_dsp_filters::{FirCoefficients, FirFilter};
    /// let mut f = FirFilter::<f32>::default();
    /// f.set_coefficients(FirCoefficients::new(&[0.0, 2.0])?)?;
    /// assert_eq!([1.0, 0.0].map(|x| f.process_sample(x)), [0.0, 2.0]);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    pub fn set_coefficients(
        &mut self,
        coefficients: impl Into<CoefficientsSource<FirCoefficients<S::Element>>>,
    ) -> Result<CoefficientsSource<FirCoefficients<S::Element>>, FilterError> {
        let coefficients = coefficients.into();
        let needed = coefficients.max_state_size();
        if needed > self.history.capacity {
            self.history = History::new(needed)?;
        }
        Ok(std::mem::replace(&mut self.coefficients, coefficients))
    }

    /// Switches to the newest published coefficients, which `process` does by itself. Call it
    /// when using [`process_sample`](Self::process_sample) with a publisher. RT-safe.
    ///
    /// ```
    /// use syrp_dsp_filters::{CoefficientsPublisher, FirCoefficients, FirFilter};
    /// let mut publisher = CoefficientsPublisher::new(FirCoefficients::<f32>::default());
    /// let mut f = FirFilter::<f32>::new(publisher.source())?;
    /// publisher.publish(FirCoefficients::new(&[0.5])?)?;
    /// f.update_coefficients();
    /// assert_eq!(f.process_sample(1.0), 0.5);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    pub fn update_coefficients(&mut self) {
        self.coefficients.latest();
    }

    /// Filters one sample per lane. RT-safe. It does not pick up published coefficients; see
    /// [`update_coefficients`](Self::update_coefficients).
    ///
    /// ```
    /// use syrp_dsp_filters::{FirCoefficients, FirFilter};
    /// use syrp_simd::F32x4;
    /// let mut f = FirFilter::<F32x4>::new(FirCoefficients::new(&[3.0])?)?;
    /// let x = F32x4::from_array([1.0, 2.0, 3.0, 4.0]);
    /// assert_eq!(f.process_sample(x).to_array(), [3.0, 6.0, 9.0, 12.0]);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[inline]
    pub fn process_sample(&mut self, x: S) -> S {
        let mut sample = [x];
        self.history
            .run(self.coefficients.current().taps(), &mut sample, false);
        sample[0]
    }

    /// The delay the filter's own structure adds: always 0, because the direct form uses each
    /// input sample at once. The delay of the response itself, which a linear-phase design
    /// has, is [`FirCoefficients::group_delay_samples`].
    ///
    /// ```
    /// assert_eq!(syrp_dsp_filters::FirFilter::<f32>::default().latency_samples(), 0);
    /// ```
    #[must_use]
    pub fn latency_samples(&self) -> usize {
        0
    }
}

impl<S: DspSample<Element: DspFloat>> Default for FirFilter<S> {
    /// A filter that passes audio through.
    fn default() -> Self {
        Self {
            coefficients: FirCoefficients::default().into(),
            history: History {
                x: vec![S::zero(); 2],
                capacity: 1,
                pos: 0,
            },
        }
    }
}

impl<S: DspSample<Element: DspFloat>> std::fmt::Debug for FirFilter<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FirFilter")
            .field("coefficients", &self.coefficients)
            .field("max_taps", &self.history.capacity)
            .finish_non_exhaustive()
    }
}

impl<S: DspSample<Element: DspFloat>> DspProcessor<S> for FirFilter<S> {
    fn prepare(&mut self, _: &DspSpec) -> Result<(), DspError> {
        self.history.clear();
        Ok(())
    }

    fn reset(&mut self) {
        self.history.clear();
    }

    fn process(&mut self, ctx: &mut ProcessContext<'_, S>) {
        let bypassed = ctx.is_bypassed();
        let taps = self.coefficients.latest().taps();
        process_in_lanes(ctx, |samples| {
            self.history.run_block(taps, samples, bypassed);
        });
    }
}

/// In a duplicator the shared state supplies the coefficients; the filter's own are not used.
impl<S: DspSample<Element: DspFloat>> LaneProcessor<CoefficientsSource<FirCoefficients<S::Element>>>
    for FirFilter<S>
{
    type Lanes = S;

    fn prepare(
        &mut self,
        _: &DspSpec,
        state: &CoefficientsSource<FirCoefficients<S::Element>>,
    ) -> Result<(), DspError> {
        let capacity = state.max_state_size();
        self.history = History::new(capacity)
            .map_err(|_| DspError::cannot_allocate("FIR history", capacity.saturating_mul(2)))?;
        Ok(())
    }

    fn reset(&mut self) {
        self.history.clear();
    }

    fn process_lanes(
        &mut self,
        state: &CoefficientsSource<FirCoefficients<S::Element>>,
        samples: &mut [S],
        bypassed: bool,
    ) {
        self.history
            .run_block(state.current().taps(), samples, bypassed);
    }
}
