// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`DelayLine`] and its [`interpolation`] types.

use std::marker::PhantomData;

use syrp_dsp_core::{DspError, DspFloat, DspProcessor, DspSample, DspSpec, ProcessContext};
use syrp_simd::{Level, dispatch};

use crate::lanes::{per_group, process_groups, snap_to_zero};

/// How a [`DelayLine`] reads between samples.
///
/// ```
/// use syrp_dsp_filters::{DelayLine, interpolation};
/// let mut line = DelayLine::<f32, interpolation::Lagrange3rd>::new(100);
/// line.set_delay(20.5);
/// assert_eq!(line.delay(), 20.5);
/// ```
#[doc(alias = "DelayLineInterpolationTypes")]
pub mod interpolation {
    use syrp_dsp_core::DspFloat;

    pub(crate) mod sealed {
        use super::{DspFloat, Kernel};

        pub trait Sealed: Send + 'static {
            /// How many samples a read adds up.
            const TAPS: usize;
            /// The kernel for a delay of `whole + fraction` samples, `fraction` in `0..1`.
            fn kernel<T: DspFloat>(whole: usize, fraction: f64) -> Kernel<T>;
        }
    }

    /// `y[n] = Σ taps[k] x[n - first - k] - feedback y[n - 1]`.
    #[derive(Debug, Clone, Copy)]
    pub struct Kernel<T> {
        pub(crate) first: usize,
        pub(crate) taps: [T; 4],
        pub(crate) feedback: T,
    }

    impl<T: DspFloat> Kernel<T> {
        fn new(first: usize, taps: [f64; 4], feedback: f64) -> Self {
            Self {
                first,
                taps: taps.map(T::from_f64),
                feedback: T::from_f64(feedback),
            }
        }
    }

    /// An interpolation type of [`DelayLine`](crate::DelayLine). Sealed: the four types of
    /// this module are the only ones.
    ///
    /// ```
    /// use syrp_dsp_filters::{DelayLine, interpolation::{Interpolation, Linear}};
    /// fn short<I: Interpolation>() -> DelayLine<f32, I> {
    ///     DelayLine::new(64)
    /// }
    /// assert_eq!(short::<Linear>().maximum_delay_in_samples(), 64);
    /// ```
    pub trait Interpolation: sealed::Sealed {}

    /// No interpolation: the delay is rounded to the nearest whole sample.
    ///
    /// ```
    /// use syrp_dsp_filters::{DelayLine, interpolation};
    /// let line = DelayLine::<f32, interpolation::None>::new(64);
    /// assert_eq!(line.delay(), 0.0);
    /// ```
    #[derive(Debug, Clone, Copy, Default)]
    pub struct None;

    /// A straight line between two samples. Cheap and safe to modulate, but it dulls the
    /// treble, most at half-sample fractions.
    ///
    /// ```
    /// use syrp_dsp_filters::{DelayLine, interpolation};
    /// let line = DelayLine::<f32, interpolation::Linear>::new(64);
    /// assert_eq!(line.delay(), 0.0);
    /// ```
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Linear;

    /// The cubic through four samples. Costs more than [`Linear`] and is much flatter; also
    /// safe to modulate. The four samples are centred on the delay from one sample up; below
    /// that they are the newest four, which is less accurate.
    ///
    /// ```
    /// use syrp_dsp_filters::{DelayLine, interpolation};
    /// let line = DelayLine::<f32, interpolation::Lagrange3rd>::new(64);
    /// assert_eq!(line.delay(), 0.0);
    /// ```
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Lagrange3rd;

    /// A first-order all-pass: exactly flat in magnitude, with a phase that is accurate at
    /// low frequencies. It has memory, so it suits fixed or slowly moving delays and one read
    /// per sample.
    ///
    /// It is stable at every delay. From 0.618 samples up its pole stays within ±0.24;
    /// towards zero the pole approaches -1, which rings near half the sample rate, and delays
    /// under 0.001 samples count as zero.
    ///
    /// ```
    /// use syrp_dsp_filters::{DelayLine, interpolation};
    /// let line = DelayLine::<f32, interpolation::Thiran>::new(64);
    /// assert_eq!(line.delay(), 0.0);
    /// ```
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Thiran;

    impl Interpolation for None {}
    impl Interpolation for Linear {}
    impl Interpolation for Lagrange3rd {}
    impl Interpolation for Thiran {}

    impl sealed::Sealed for None {
        const TAPS: usize = 1;
        fn kernel<T: DspFloat>(whole: usize, fraction: f64) -> Kernel<T> {
            let up = usize::from(fraction >= 0.5);
            Kernel::new(whole + up, [1.0, 0.0, 0.0, 0.0], 0.0)
        }
    }

    impl sealed::Sealed for Linear {
        const TAPS: usize = 2;
        fn kernel<T: DspFloat>(whole: usize, fraction: f64) -> Kernel<T> {
            Kernel::new(whole, [1.0 - fraction, fraction, 0.0, 0.0], 0.0)
        }
    }

    impl sealed::Sealed for Lagrange3rd {
        const TAPS: usize = 4;
        fn kernel<T: DspFloat>(whole: usize, fraction: f64) -> Kernel<T> {
            // With the delay in the middle interval of the four points the cubic is at its
            // most accurate.
            let shift = whole.min(1);
            let d = fraction + shift as f64;
            let taps = std::array::from_fn(|k| {
                let others = (0..4).filter(|&j| j != k);
                others
                    .map(|j| (d - j as f64) / (k as f64 - j as f64))
                    .product()
            });
            Kernel::new(whole - shift, taps, 0.0)
        }
    }

    impl sealed::Sealed for Thiran {
        const TAPS: usize = 2;
        fn kernel<T: DspFloat>(whole: usize, fraction: f64) -> Kernel<T> {
            // The all-pass (a + z⁻¹)/(1 + a z⁻¹), a = (1 - d)/(1 + d), delays by d at DC.
            // Moving a whole sample into d where possible keeps d in 0.618..1.618, where the
            // largest |a| is smallest.
            let shift = usize::from(fraction < 0.618 && whole > 0);
            let d = fraction + shift as f64;
            if d < 1e-3 {
                return Kernel::new(0, [1.0, 0.0, 0.0, 0.0], 0.0);
            }
            let a = (1.0 - d) / (1.0 + d);
            Kernel::new(whole - shift, [a, 1.0, 0.0, 0.0], a)
        }
    }
}

use interpolation::{Interpolation, Kernel, Linear};

/// Samples a read may need beyond the longest delay, plus the one that is being written.
const MARGIN: usize = 4;

/// A delay line with a fractional delay (JUCE's `dsp::DelayLine`), the base of choruses,
/// flangers and echoes.
///
/// Per sample, push the input and then pop the output: a delay of 0 returns the sample just
/// pushed, and a whole number of samples is exact with every interpolation. `I` chooses what
/// happens [between samples](interpolation); none of the types adds latency to the delay that
/// was set. [`process`](DspProcessor::process) does the push and pop for whole blocks.
///
/// The memory for a delay of up to
/// [`maximum_delay_in_samples`](Self::maximum_delay_in_samples) is reserved by
/// [`prepare`](DspProcessor::prepare), for each channel, so nothing else allocates except
/// [`set_maximum_delay_in_samples`](Self::set_maximum_delay_in_samples). For lane packs,
/// `channel` counts packs, as in
/// [`StateVariableTptFilter`](crate::StateVariableTptFilter), and one delay applies to every
/// lane. While bypassed the input passes through and the line keeps running.
///
/// ```
/// use syrp_audio_api::ProcessConfig;
/// use syrp_dsp_core::{DspProcessor, DspSpec};
/// let mut line = syrp_dsp_filters::DelayLine::<f32>::new(48_000);
/// line.prepare(&DspSpec::new(ProcessConfig::new(48_000.0, 64)?, 1))?;
/// line.set_delay(2.5);
/// let out = [1.0, 0.0, 0.0, 0.0, 0.0].map(|x| {
///     line.push_sample(0, x);
///     line.pop_sample(0, None, true)
/// });
/// assert_eq!(out, [0.0, 0.0, 0.5, 0.5, 0.0]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[doc(alias = "dsp::DelayLine")]
#[derive(Debug, Clone)]
pub struct DelayLine<S: DspSample, I = Linear> {
    max: usize,
    delay: f64,
    kernel: Kernel<S::Element>,
    /// One ring of `max + MARGIN` samples after another.
    rings: Vec<S>,
    heads: Vec<Head<S>>,
    interpolation: PhantomData<I>,
}

/// Where one ring is written and read, and the last output for recursive interpolation.
#[derive(Debug, Clone, Copy)]
struct Head<S> {
    write: usize,
    read: usize,
    last: [S; 1],
}

impl<S: DspSample> Head<S> {
    fn new() -> Self {
        Self {
            write: 0,
            read: 0,
            last: [S::zero()],
        }
    }

    #[inline(always)]
    fn push(&mut self, ring: &mut [S], x: S) {
        ring[self.write] = x;
        self.write = following(self.write, ring.len());
    }

    #[inline(always)]
    fn pop<I: Interpolation>(&mut self, ring: &[S], k: &Kernel<S::Element>, advance: bool) -> S {
        let mut at = if self.read >= k.first {
            self.read - k.first
        } else {
            self.read + ring.len() - k.first
        };
        let mut y = S::zero() - S::splat(k.feedback) * self.last[0];
        for &tap in &k.taps[..I::TAPS] {
            y += ring[at] * S::splat(tap);
            at = if at == 0 { ring.len() } else { at } - 1;
        }
        if advance {
            self.last[0] = y;
            self.read = following(self.read, ring.len());
        }
        y
    }

    #[inline(always)]
    fn run<I: Interpolation>(
        &mut self,
        ring: &mut [S],
        k: &Kernel<S::Element>,
        samples: &mut [S],
        bypassed: bool,
    ) {
        for sample in samples {
            self.push(ring, *sample);
            let y = self.pop::<I>(ring, k, true);
            if !bypassed {
                *sample = y;
            }
        }
    }
}

#[inline(always)]
fn following(at: usize, len: usize) -> usize {
    if at + 1 == len { 0 } else { at + 1 }
}

impl<S: DspSample<Element: DspFloat>, I: Interpolation> DelayLine<S, I> {
    /// A line for delays of up to `max_delay` samples, with a delay of 0 and no channels yet.
    ///
    /// ```
    /// use syrp_dsp_filters::{DelayLine, interpolation::Thiran};
    /// let line = DelayLine::<f64, Thiran>::new(1_000);
    /// assert_eq!(line.maximum_delay_in_samples(), 1_000);
    /// ```
    #[must_use]
    pub fn new(max_delay: usize) -> Self {
        Self {
            max: max_delay,
            delay: 0.0,
            kernel: I::kernel(0, 0.0),
            rings: Vec::new(),
            heads: Vec::new(),
            interpolation: PhantomData,
        }
    }

    /// Sets the delay in samples for every channel, held to 0 and the maximum (NaN counts as
    /// 0). RT-safe, at any rate.
    ///
    /// ```
    /// let mut line = syrp_dsp_filters::DelayLine::<f32>::new(100);
    /// line.set_delay(250.0);
    /// assert_eq!(line.delay(), 100.0);
    /// ```
    pub fn set_delay(&mut self, samples: f32) {
        let delay = f64::from(samples).max(0.0).min(self.max as f64);
        if delay != self.delay {
            self.delay = delay;
            self.kernel = I::kernel(delay as usize, delay.fract());
        }
    }

    /// The delay in samples.
    ///
    /// ```
    /// assert_eq!(syrp_dsp_filters::DelayLine::<f32>::new(100).delay(), 0.0);
    /// ```
    #[must_use]
    pub fn delay(&self) -> f32 {
        self.delay as f32
    }

    /// The longest delay the line can hold, in samples.
    ///
    /// ```
    /// assert_eq!(syrp_dsp_filters::DelayLine::<f32>::new(7).maximum_delay_in_samples(), 7);
    /// ```
    #[must_use]
    pub fn maximum_delay_in_samples(&self) -> usize {
        self.max
    }

    /// Changes the longest delay, which clears the line and shortens the delay if it is now
    /// too long. Not RT-safe: it allocates. After an error the line is as it was.
    ///
    /// # Errors
    /// [`DspError::CannotAllocate`] if the memory is not available.
    ///
    /// ```
    /// let mut line = syrp_dsp_filters::DelayLine::<f32>::new(10);
    /// line.set_maximum_delay_in_samples(500)?;
    /// assert_eq!(line.maximum_delay_in_samples(), 500);
    /// # Ok::<(), syrp_dsp_core::DspError>(())
    /// ```
    pub fn set_maximum_delay_in_samples(&mut self, max_delay: usize) -> Result<(), DspError> {
        self.rings = rings(max_delay, self.heads.len())?;
        self.max = max_delay;
        self.heads.fill(Head::new());
        self.set_delay(self.delay as f32);
        Ok(())
    }

    fn ring_len(&self) -> usize {
        self.max + MARGIN
    }

    /// Writes one sample to `channel`, or to pack `channel` when `S` is a lane pack. RT-safe.
    ///
    /// # Panics
    /// If the line was not prepared for that channel.
    ///
    /// ```
    /// use syrp_audio_api::ProcessConfig;
    /// use syrp_dsp_core::{DspProcessor, DspSpec};
    /// let mut line = syrp_dsp_filters::DelayLine::<f32>::new(10);
    /// line.prepare(&DspSpec::new(ProcessConfig::new(48_000.0, 1)?, 1))?;
    /// line.push_sample(0, 0.25);
    /// assert_eq!(line.pop_sample(0, None, true), 0.25);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[inline]
    pub fn push_sample(&mut self, channel: usize, x: S) {
        let len = self.ring_len();
        let ring = &mut self.rings[channel * len..][..len];
        self.heads[channel].push(ring, x);
    }

    /// Reads one sample from `channel`, or from pack `channel` when `S` is a lane pack.
    /// RT-safe.
    ///
    /// `delay` first [sets the delay](Self::set_delay) for this and later reads; `None` keeps
    /// it. For several taps, pass `false` for `update_read_pointer` on all reads but the last
    /// of each sample: such a read moves nothing.
    /// [`Thiran`](interpolation::Thiran) continues from its last output, so its extra taps are
    /// right only at whole delays.
    ///
    /// # Panics
    /// If the line was not prepared for that channel.
    ///
    /// ```
    /// use syrp_audio_api::ProcessConfig;
    /// use syrp_dsp_core::{DspProcessor, DspSpec};
    /// let mut line = syrp_dsp_filters::DelayLine::<f32>::new(10);
    /// line.prepare(&DspSpec::new(ProcessConfig::new(48_000.0, 1)?, 1))?;
    /// let out = [1.0, 0.0, 0.0, 0.0].map(|x| {
    ///     line.push_sample(0, x);
    ///     line.pop_sample(0, Some(1.0), false) + line.pop_sample(0, Some(3.0), true)
    /// });
    /// assert_eq!(out, [0.0, 1.0, 0.0, 1.0]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[inline]
    pub fn pop_sample(
        &mut self,
        channel: usize,
        delay: Option<f32>,
        update_read_pointer: bool,
    ) -> S {
        if let Some(samples) = delay {
            self.set_delay(samples);
        }
        let len = self.ring_len();
        let ring = &self.rings[channel * len..][..len];
        self.heads[channel].pop::<I>(ring, &self.kernel, update_read_pointer)
    }
}

/// `groups` silent rings for delays of up to `max` samples.
fn rings<S: DspSample>(max: usize, groups: usize) -> Result<Vec<S>, DspError> {
    let len = max.saturating_add(MARGIN).saturating_mul(groups);
    let mut rings = Vec::new();
    rings
        .try_reserve_exact(len)
        .map_err(|_| DspError::cannot_allocate("delay line", len))?;
    rings.resize(len, S::zero());
    Ok(rings)
}

impl<S: DspSample<Element: DspFloat>, I: Interpolation> Default for DelayLine<S, I> {
    /// A line that can only pass its input through, until
    /// [`set_maximum_delay_in_samples`](Self::set_maximum_delay_in_samples).
    fn default() -> Self {
        Self::new(0)
    }
}

impl<S: DspSample<Element: DspFloat>, I: Interpolation> DspProcessor<S> for DelayLine<S, I> {
    fn prepare(&mut self, spec: &DspSpec) -> Result<(), DspError> {
        let heads = per_group::<S, _>(spec.channels(), Head::new())?;
        self.rings = rings(self.max, heads.len())?;
        self.heads = heads;
        Ok(())
    }

    fn reset(&mut self) {
        self.rings.fill(S::zero());
        self.heads.fill(Head::new());
    }

    fn process(&mut self, ctx: &mut ProcessContext<'_, S>) {
        let bypassed = ctx.is_bypassed();
        let (k, len) = (&self.kernel, self.max + MARGIN);
        process_groups(ctx, self.heads.len(), |group, samples| {
            let head = &mut self.heads[group];
            let ring = &mut self.rings[group * len..][..len];
            dispatch!(Level::detect(), _simd => head.run::<I>(ring, k, samples, bypassed),
                scalar => head.run::<I>(ring, k, samples, bypassed));
            snap_to_zero(&mut head.last);
        });
    }
}
