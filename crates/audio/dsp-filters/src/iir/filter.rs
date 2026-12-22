// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`IirFilter`], the transposed direct form II runner.

use syrp_dsp_core::{
    DspError, DspFloat, DspProcessor, DspSample, DspSpec, LaneProcessor, ProcessContext,
};
use syrp_simd::{Level, dispatch};

use super::{IirCoefficients, MAX_ORDER};
use crate::CoefficientsSource;
use crate::lanes::{process_in_lanes, snap_to_zero};

/// An IIR filter in transposed direct form II (JUCE's `dsp::IIR::Filter`).
///
/// It is a mono filter per lane of `S`: `IirFilter<f32>` filters one channel, `IirFilter<F32x8>`
/// up to eight channels (channel `c` in lane `c`) with the same coefficients. Each lane gives
/// exactly the samples `IirFilter<f32>` gives. For any number of channels, put it in a
/// [`ProcessorDuplicator`](syrp_dsp_core::ProcessorDuplicator) whose state is the
/// [`CoefficientsSource`].
///
/// # Real-time safety
/// The state is stored inline, so nothing but [`new`](Self::new) allocates, whatever the
/// order. [`process`](DspProcessor::process) first switches to the newest coefficients of a
/// [`CoefficientsPublisher`](crate::CoefficientsPublisher); the state is kept, and the
/// change takes effect at the block boundary.
///
/// While bypassed the filter outputs its input and keeps its state running, so leaving bypass
/// does not click.
///
/// A block with more than `S::LANES` channels is a mistake: debug builds panic, and release
/// builds pass the extra channels through unfiltered.
///
/// ```
/// use syrp_dsp_core::{DspSpec, DspProcessor, ProcessContext, ProcessorDuplicator};
/// use syrp_audio_api::{AudioBlockMut, ProcessConfig};
/// use syrp_dsp_filters::{CoefficientsPublisher, IirCoefficients, IirFilter};
/// use syrp_simd::F32x8;
/// let mut publisher = CoefficientsPublisher::new(IirCoefficients::<f32>::default());
/// // Twelve channels in two packs of eight lanes, all following the publisher.
/// let mut filters = ProcessorDuplicator::new(publisher.source(), IirFilter::<F32x8>::default);
/// filters.prepare(&DspSpec::new(ProcessConfig::new(48_000.0, 32)?, 12))?;
/// publisher.publish(IirCoefficients::new(&[0.5], &[1.0])?)?;
/// filters.state_mut().latest(); // on the audio thread, before `process`
/// let mut data = [1.0_f32; 12 * 32];
/// filters.process(&mut ProcessContext::replacing(AudioBlockMut::new(&mut data, 12, 32, 32)?));
/// assert_eq!(data, [0.5; 12 * 32]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[doc(alias = "dsp::IIR::Filter")]
pub struct IirFilter<S: DspSample<Element: DspFloat>> {
    coefficients: CoefficientsSource<IirCoefficients<S::Element>>,
    state: State<S>,
}

/// The filter memories, and the order they were last used with.
#[derive(Debug, Clone, Copy)]
struct State<S> {
    s: [S; MAX_ORDER],
    order: usize,
}

impl<S: DspSample<Element: DspFloat>> State<S> {
    #[inline(always)]
    fn clear(&mut self) {
        *self = Self {
            s: [S::zero(); MAX_ORDER],
            order: 0,
        };
    }

    /// Filters `samples` in place. When `bypassed`, only the state changes.
    #[inline(always)]
    fn run(&mut self, c: &IirCoefficients<S::Element>, samples: &mut [S], bypassed: bool) {
        // Memories a lower order left behind must not come back when the order grows again.
        for s in &mut self.s[c.order.min(self.order)..self.order] {
            *s = S::zero();
        }
        self.order = c.order;
        // The literal orders let the compiler unroll the common cases.
        match c.order {
            1 => self.run_order(c, 1, samples, bypassed),
            2 => self.run_order(c, 2, samples, bypassed),
            n => self.run_order(c, n, samples, bypassed),
        }
    }

    #[inline(always)]
    fn run_order(
        &mut self,
        c: &IirCoefficients<S::Element>,
        order: usize,
        samples: &mut [S],
        bypassed: bool,
    ) {
        let (b, a, s) = (&c.b[..=order], &c.a[..=order], &mut self.s[..order]);
        for sample in samples {
            let x = *sample;
            let y = x * S::splat(b[0]) + s.first().copied().unwrap_or_default();
            for i in 0..order {
                let next = if i + 1 < order { s[i + 1] } else { S::zero() };
                s[i] = x * S::splat(b[i + 1]) - y * S::splat(a[i + 1]) + next;
            }
            if !bypassed {
                *sample = y;
            }
        }
    }

    /// One block: `run` compiled for the CPU's SIMD level, then the denormal snap.
    #[inline(always)]
    fn run_block(&mut self, c: &IirCoefficients<S::Element>, samples: &mut [S], bypassed: bool) {
        dispatch!(Level::detect(), _simd => self.run(c, samples, bypassed),
            scalar => self.run(c, samples, bypassed));
        snap_to_zero(&mut self.s[..self.order]);
    }
}

impl<S: DspSample<Element: DspFloat>> IirFilter<S> {
    /// A filter running `coefficients`: an [`IirCoefficients`], an
    /// [`Arc`](std::sync::Arc) of one, or a publisher's [`CoefficientsSource`].
    ///
    /// ```
    /// use syrp_dsp_filters::{IirCoefficients, IirFilter};
    /// let mut f = IirFilter::<f32>::new(IirCoefficients::new(&[1.0], &[1.0, -0.5])?);
    /// assert_eq!([1.0, 0.0, 0.0].map(|x| f.process_sample(x)), [1.0, 0.5, 0.25]);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[must_use]
    pub fn new(coefficients: impl Into<CoefficientsSource<IirCoefficients<S::Element>>>) -> Self {
        Self {
            coefficients: coefficients.into(),
            state: State {
                s: [S::zero(); MAX_ORDER],
                order: 0,
            },
        }
    }

    /// The coefficients in use.
    ///
    /// ```
    /// use syrp_dsp_filters::{IirCoefficients, IirFilter};
    /// assert_eq!(IirFilter::<f64>::default().coefficients(), &IirCoefficients::default());
    /// ```
    #[must_use]
    pub fn coefficients(&self) -> &IirCoefficients<S::Element> {
        self.coefficients.current()
    }

    /// Replaces the coefficients, keeping the filter state, and hands back the previous
    /// source. RT-safe if the new source already exists (an `Arc` or a source, not a bare
    /// [`IirCoefficients`], which is boxed here) and the returned one is dropped elsewhere.
    ///
    /// ```
    /// use syrp_dsp_filters::{IirCoefficients, IirFilter};
    /// let mut f = IirFilter::<f32>::default();
    /// let old = f.set_coefficients(IirCoefficients::new(&[3.0], &[1.0])?);
    /// assert_eq!(old.current().order(), 0);
    /// assert_eq!(f.process_sample(2.0), 6.0);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    pub fn set_coefficients(
        &mut self,
        coefficients: impl Into<CoefficientsSource<IirCoefficients<S::Element>>>,
    ) -> CoefficientsSource<IirCoefficients<S::Element>> {
        std::mem::replace(&mut self.coefficients, coefficients.into())
    }

    /// Switches to the newest published coefficients, which `process` does by itself. Call it
    /// when using [`process_sample`](Self::process_sample) with a publisher. RT-safe.
    ///
    /// ```
    /// use syrp_dsp_filters::{CoefficientsPublisher, IirCoefficients, IirFilter};
    /// let mut publisher = CoefficientsPublisher::new(IirCoefficients::<f32>::default());
    /// let mut f = IirFilter::<f32>::new(publisher.source());
    /// publisher.publish(IirCoefficients::new(&[0.5], &[1.0])?)?;
    /// f.update_coefficients();
    /// assert_eq!(f.process_sample(1.0), 0.5);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    pub fn update_coefficients(&mut self) {
        self.coefficients.latest();
    }

    /// Sets every state variable to `value` ([`reset`](DspProcessor::reset) sets them to
    /// zero). RT-safe.
    ///
    /// ```
    /// use syrp_dsp_filters::{IirCoefficients, IirFilter};
    /// let mut f = IirFilter::<f32>::new(IirCoefficients::new(&[1.0], &[1.0, -0.5])?);
    /// f.reset_to(3.0);
    /// assert_eq!(f.process_sample(1.0), 4.0);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    pub fn reset_to(&mut self, value: S) {
        let order = self.coefficients.current().order;
        self.state.clear();
        self.state.s[..order].fill(value);
        self.state.order = order;
    }

    /// Filters one sample per lane. RT-safe. Unlike `process` it neither picks up published
    /// coefficients nor snaps denormals; see
    /// [`update_coefficients`](Self::update_coefficients) and
    /// [`snap_to_zero`](Self::snap_to_zero).
    ///
    /// ```
    /// use syrp_dsp_filters::{IirCoefficients, IirFilter};
    /// use syrp_simd::F32x4;
    /// let mut f = IirFilter::<F32x4>::new(IirCoefficients::new(&[2.0, 1.0], &[1.0])?);
    /// let x = F32x4::from_array([1.0, 2.0, 3.0, 4.0]);
    /// assert_eq!(f.process_sample(x).to_array(), [2.0, 4.0, 6.0, 8.0]);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[inline]
    pub fn process_sample(&mut self, x: S) -> S {
        let mut sample = [x];
        self.state
            .run(self.coefficients.current(), &mut sample, false);
        sample[0]
    }

    /// Sets state variables that have decayed below 1e-20 (-400 dB) to zero, so that a silent
    /// input cannot leave the filter computing with slow denormal numbers. `process` does
    /// this after every block; after [`process_sample`](Self::process_sample), call it now
    /// and then. RT-safe.
    ///
    /// ```
    /// use syrp_dsp_filters::{IirCoefficients, IirFilter};
    /// let mut f = IirFilter::<f32>::new(IirCoefficients::new(&[1.0], &[1.0, -0.5])?);
    /// f.process_sample(1e-30);
    /// f.snap_to_zero();
    /// assert_eq!(f.process_sample(0.0), 0.0);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    #[doc(alias = "snapToZero")]
    pub fn snap_to_zero(&mut self) {
        snap_to_zero(&mut self.state.s);
    }
}

impl<S: DspSample<Element: DspFloat>> Default for IirFilter<S> {
    /// A filter that passes audio through.
    fn default() -> Self {
        Self::new(IirCoefficients::default())
    }
}

impl<S: DspSample<Element: DspFloat>> std::fmt::Debug for IirFilter<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IirFilter")
            .field("coefficients", &self.coefficients)
            .field("state", &&self.state.s[..self.state.order])
            .finish()
    }
}

impl<S: DspSample<Element: DspFloat>> DspProcessor<S> for IirFilter<S> {
    fn prepare(&mut self, _: &DspSpec) -> Result<(), DspError> {
        self.state.clear();
        Ok(())
    }

    fn reset(&mut self) {
        self.state.clear();
    }

    fn process(&mut self, ctx: &mut ProcessContext<'_, S>) {
        let bypassed = ctx.is_bypassed();
        let c = self.coefficients.latest();
        process_in_lanes(ctx, |samples| self.state.run_block(c, samples, bypassed));
    }
}

/// In a duplicator the shared state supplies the coefficients; the filter's own are not used.
impl<S: DspSample<Element: DspFloat>> LaneProcessor<CoefficientsSource<IirCoefficients<S::Element>>>
    for IirFilter<S>
{
    type Lanes = S;

    fn prepare(
        &mut self,
        _: &DspSpec,
        _: &CoefficientsSource<IirCoefficients<S::Element>>,
    ) -> Result<(), DspError> {
        self.state.clear();
        Ok(())
    }

    fn reset(&mut self) {
        self.state.clear();
    }

    fn process_lanes(
        &mut self,
        state: &CoefficientsSource<IirCoefficients<S::Element>>,
        samples: &mut [S],
        bypassed: bool,
    ) {
        self.state.run_block(state.current(), samples, bypassed);
    }
}
