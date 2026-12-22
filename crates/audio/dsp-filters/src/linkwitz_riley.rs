// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`LinkwitzRileyFilter`], a fourth-order crossover.

use std::f64::consts::SQRT_2;

use syrp_dsp_core::{DspError, DspFloat, DspProcessor, DspSample, DspSpec, ProcessContext};
use syrp_simd::{Level, dispatch};

use crate::lanes::{per_group, process_groups, snap_to_zero};
use crate::tpt::{Gains, Integrators, warp_lanes};

/// Which output of a [`LinkwitzRileyFilter`] to use.
///
/// ```
/// use syrp_dsp_filters::LinkwitzRileyFilterType;
/// assert_eq!(LinkwitzRileyFilterType::default(), LinkwitzRileyFilterType::LowPass);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum LinkwitzRileyFilterType {
    /// 24 dB per octave above the cutoff, -6 dB at it.
    #[default]
    LowPass,
    /// 24 dB per octave below the cutoff, -6 dB at it.
    HighPass,
    /// The sum of the other two: unit gain everywhere.
    AllPass,
}

/// A fourth-order Linkwitz-Riley crossover (JUCE's `dsp::LinkwitzRileyFilter`): two
/// Butterworth filters in series per band, on topology-preserving integrators.
///
/// The low and high bands are in phase and add up to an all-pass, so splitting a signal and
/// mixing the bands back keeps its magnitude. [`process`](DspProcessor::process) outputs the
/// response that [`set_type`](Self::set_type) chose;
/// [`process_sample_bands`](Self::process_sample_bands) gives both bands.
///
/// Channels, lanes, bypass and the cutoff range work as in
/// [`StateVariableTptFilter`](crate::StateVariableTptFilter). Defaults: low-pass, 2 kHz,
/// 44.1 kHz until prepared.
///
/// ```
/// use syrp_audio_api::ProcessConfig;
/// use syrp_dsp_core::{DspProcessor, DspSpec};
/// let mut crossover = syrp_dsp_filters::LinkwitzRileyFilter::<f64>::new();
/// crossover.prepare(&DspSpec::new(ProcessConfig::new(48_000.0, 64)?, 1))?;
/// crossover.set_cutoff_frequency(500.0);
/// let mut energy = 0.0;
/// for n in 0..4_000 {
///     let (low, high) = crossover.process_sample_bands(0, f64::from(n == 0));
///     energy += (low + high).powi(2);
/// }
/// assert!((energy - 1.0).abs() < 1e-9); // the sum is an all-pass
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[doc(alias = "dsp::LinkwitzRileyFilter")]
#[derive(Debug, Clone)]
pub struct LinkwitzRileyFilter<S> {
    kind: LinkwitzRileyFilterType,
    cutoff: S,
    sample_rate: f64,
    gains: Gains<S>,
    states: Vec<Stages<S>>,
}

/// The shared first stage, then the second stages of the low and the high band.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Stages<S>([Integrators<S>; 3]);

/// The two bands and their sum.
struct Bands<S> {
    low: S,
    high: S,
    all: S,
}

impl<S: DspSample> Stages<S> {
    fn filled(value: S) -> Self {
        Self([Integrators([value; 2]); 3])
    }

    /// With `D = s² + √2 s + 1`, the bands `1/D²` and `s⁴/D²` sum to
    /// `(s⁴ + 1)/D² = (s² - √2 s + 1)/D`, which the first stage gives directly.
    #[inline(always)]
    fn step(&mut self, c: &Gains<S>, x: S) -> Bands<S> {
        let [first, low, high] = &mut self.0;
        let y = first.step(c, x);
        Bands {
            low: low.step(c, y.low).low,
            high: high.step(c, y.high).high,
            all: y.low - y.band * c.damping + y.high,
        }
    }

    #[inline(always)]
    fn run(
        &mut self,
        c: &Gains<S>,
        kind: LinkwitzRileyFilterType,
        samples: &mut [S],
        bypassed: bool,
    ) {
        for sample in samples {
            let y = kind.pick(self.step(c, *sample));
            if !bypassed {
                *sample = y;
            }
        }
    }
}

impl LinkwitzRileyFilterType {
    #[inline(always)]
    fn pick<S>(self, y: Bands<S>) -> S {
        match self {
            Self::LowPass => y.low,
            Self::HighPass => y.high,
            Self::AllPass => y.all,
        }
    }
}

impl<S: DspSample<Element: DspFloat>> LinkwitzRileyFilter<S> {
    /// A crossover with the default parameters and no channels yet.
    ///
    /// ```
    /// let f = syrp_dsp_filters::LinkwitzRileyFilter::<f32>::new();
    /// assert_eq!(f.cutoff_frequency(), 2_000.0);
    /// ```
    #[must_use]
    pub fn new() -> Self {
        let mut f = Self {
            kind: LinkwitzRileyFilterType::default(),
            cutoff: S::zero(),
            sample_rate: 44_100.0,
            gains: Gains::new(S::one(), S::one()),
            states: Vec::new(),
        };
        f.set_cutoff_frequency(S::splat(S::Element::from_f64(2_000.0)));
        f
    }

    /// Selects the response of `process` and [`process_sample`](Self::process_sample).
    /// RT-safe; every response is always computed, so a switch leaves no stale state.
    ///
    /// ```
    /// use syrp_dsp_filters::{LinkwitzRileyFilter, LinkwitzRileyFilterType};
    /// let mut f = LinkwitzRileyFilter::<f32>::new();
    /// f.set_type(LinkwitzRileyFilterType::HighPass);
    /// assert_eq!(f.filter_type(), LinkwitzRileyFilterType::HighPass);
    /// ```
    pub fn set_type(&mut self, kind: LinkwitzRileyFilterType) {
        self.kind = kind;
    }

    /// Sets the crossover frequency in Hz, per lane. RT-safe, at any rate; it costs one
    /// `tan` per lane. The filter uses the nearest frequency between 0.001 Hz and 0.499 of
    /// the sample rate.
    ///
    /// ```
    /// let mut f = syrp_dsp_filters::LinkwitzRileyFilter::<f32>::new();
    /// f.set_cutoff_frequency(120.0);
    /// assert_eq!(f.cutoff_frequency(), 120.0);
    /// ```
    pub fn set_cutoff_frequency(&mut self, hz: S) {
        self.cutoff = hz;
        let damping = S::splat(S::Element::from_f64(SQRT_2));
        self.gains = Gains::new(warp_lanes(hz, self.sample_rate), damping);
    }

    /// The response in use.
    ///
    /// ```
    /// use syrp_dsp_filters::{LinkwitzRileyFilter, LinkwitzRileyFilterType};
    /// let f = LinkwitzRileyFilter::<f32>::new();
    /// assert_eq!(f.filter_type(), LinkwitzRileyFilterType::LowPass);
    /// ```
    #[doc(alias = "getType")]
    #[must_use]
    pub fn filter_type(&self) -> LinkwitzRileyFilterType {
        self.kind
    }

    /// The crossover frequency as it was set, in Hz.
    ///
    /// ```
    /// let f = syrp_dsp_filters::LinkwitzRileyFilter::<f64>::new();
    /// assert_eq!(f.cutoff_frequency(), 2_000.0);
    /// ```
    #[must_use]
    pub fn cutoff_frequency(&self) -> S {
        self.cutoff
    }

    /// Filters one sample of `channel`, or of pack `channel` when `S` is a lane pack, with
    /// the chosen response. RT-safe. After the last sample of a block, call
    /// [`snap_to_zero`](Self::snap_to_zero).
    ///
    /// # Panics
    /// If the filter was not prepared for that channel.
    ///
    /// ```
    /// use syrp_audio_api::ProcessConfig;
    /// use syrp_dsp_core::{DspProcessor, DspSpec};
    /// let mut f = syrp_dsp_filters::LinkwitzRileyFilter::<f32>::new();
    /// f.prepare(&DspSpec::new(ProcessConfig::new(48_000.0, 1)?, 1))?;
    /// assert!(f.process_sample(0, 1.0) > 0.0);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[inline]
    pub fn process_sample(&mut self, channel: usize, x: S) -> S {
        self.kind.pick(self.states[channel].step(&self.gains, x))
    }

    /// Splits one sample into `(low, high)`; otherwise as
    /// [`process_sample`](Self::process_sample).
    ///
    /// # Panics
    /// If the filter was not prepared for that channel.
    ///
    /// ```
    /// use syrp_audio_api::ProcessConfig;
    /// use syrp_dsp_core::{DspProcessor, DspSpec};
    /// let mut f = syrp_dsp_filters::LinkwitzRileyFilter::<f32>::new();
    /// f.prepare(&DspSpec::new(ProcessConfig::new(48_000.0, 1)?, 1))?;
    /// let (low, high) = f.process_sample_bands(0, 1.0);
    /// assert!(low < 0.001 && high > 0.6); // a click is mostly treble
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[inline]
    pub fn process_sample_bands(&mut self, channel: usize, x: S) -> (S, S) {
        let y = self.states[channel].step(&self.gains, x);
        (y.low, y.high)
    }

    /// Sets state variables that have decayed below 1e-20 to zero, which `process` does after
    /// every block. RT-safe.
    ///
    /// ```
    /// syrp_dsp_filters::LinkwitzRileyFilter::<f32>::new().snap_to_zero();
    /// ```
    #[doc(alias = "snapToZero")]
    pub fn snap_to_zero(&mut self) {
        let stages = self.states.iter_mut().flat_map(|s| &mut s.0);
        stages.for_each(|s| snap_to_zero(&mut s.0));
    }
}

impl<S: DspSample<Element: DspFloat>> Default for LinkwitzRileyFilter<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S: DspSample<Element: DspFloat>> DspProcessor<S> for LinkwitzRileyFilter<S> {
    fn prepare(&mut self, spec: &DspSpec) -> Result<(), DspError> {
        self.states = per_group::<S, _>(spec.channels(), Stages::filled(S::zero()))?;
        self.sample_rate = spec.sample_rate();
        self.set_cutoff_frequency(self.cutoff);
        Ok(())
    }

    fn reset(&mut self) {
        self.states.fill(Stages::filled(S::zero()));
    }

    fn process(&mut self, ctx: &mut ProcessContext<'_, S>) {
        let bypassed = ctx.is_bypassed();
        let (c, kind) = (&self.gains, self.kind);
        process_groups(ctx, self.states.len(), |group, samples| {
            let s = &mut self.states[group];
            dispatch!(Level::detect(), _simd => s.run(c, kind, samples, bypassed),
                scalar => s.run(c, kind, samples, bypassed));
            s.0.iter_mut().for_each(|s| snap_to_zero(&mut s.0));
        });
    }
}
