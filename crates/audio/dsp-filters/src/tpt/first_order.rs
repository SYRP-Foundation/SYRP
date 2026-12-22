// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`FirstOrderTptFilter`].

use syrp_dsp_core::{DspError, DspFloat, DspProcessor, DspSample, DspSpec, ProcessContext};
use syrp_simd::{Level, dispatch};

use super::warp_lanes;
use crate::lanes::{per_group, process_groups, snap_to_zero};

/// Which output of a [`FirstOrderTptFilter`] to use.
///
/// ```
/// use syrp_dsp_filters::FirstOrderTptFilterType;
/// assert_eq!(FirstOrderTptFilterType::default(), FirstOrderTptFilterType::LowPass);
/// ```
#[doc(alias = "FirstOrderTPTFilterType")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum FirstOrderTptFilterType {
    /// 6 dB per octave above the cutoff, unit gain at DC.
    #[default]
    LowPass,
    /// 6 dB per octave below the cutoff, unit gain at Nyquist.
    HighPass,
    /// Unit gain everywhere, phase from 0 at DC through -90° at the cutoff to -180°.
    AllPass,
}

/// A first-order filter with a topology-preserving integrator (JUCE's
/// `dsp::FirstOrderTPTFilter`), safe to modulate at audio rate.
///
/// Channels, lanes, bypass and the cutoff range work as in
/// [`StateVariableTptFilter`](crate::StateVariableTptFilter). Defaults: low-pass, 1 kHz,
/// 44.1 kHz until prepared.
///
/// ```
/// use syrp_audio_api::ProcessConfig;
/// use syrp_dsp_core::{DspProcessor, DspSpec};
/// use syrp_dsp_filters::{FirstOrderTptFilter, FirstOrderTptFilterType};
/// let mut f = FirstOrderTptFilter::<f64>::new();
/// f.prepare(&DspSpec::new(ProcessConfig::new(48_000.0, 64)?, 1))?;
/// f.set_type(FirstOrderTptFilterType::AllPass);
/// let energy: f64 = (0..2_000).map(|n| f.process_sample(0, f64::from(n == 0)).powi(2)).sum();
/// assert!((energy - 1.0).abs() < 1e-9); // an all-pass keeps the energy
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[doc(alias = "dsp::FirstOrderTPTFilter")]
#[derive(Debug, Clone)]
pub struct FirstOrderTptFilter<S> {
    kind: FirstOrderTptFilterType,
    cutoff: S,
    sample_rate: f64,
    /// `g / (1 + g)` with `g = tan(π f / fs)`.
    gain: S,
    /// One integrator per pack of channels.
    states: Vec<[S; 1]>,
}

/// One step of the low-pass; `gain` is `g / (1 + g)`.
#[inline(always)]
pub(crate) fn one_pole<S: DspSample>(s: &mut S, gain: S, x: S) -> S {
    let v = (x - *s) * gain;
    let low = v + *s;
    *s = low + v;
    low
}

/// `g / (1 + g)` for a cutoff in Hz.
#[inline]
pub(crate) fn one_pole_gain<S: DspSample<Element: DspFloat>>(cutoff: S, sample_rate: f64) -> S {
    let g = warp_lanes(cutoff, sample_rate);
    g / (S::one() + g)
}

impl FirstOrderTptFilterType {
    #[inline(always)]
    fn step<S: DspSample>(self, s: &mut S, gain: S, x: S) -> S {
        let low = one_pole(s, gain, x);
        match self {
            Self::LowPass => low,
            Self::HighPass => x - low,
            Self::AllPass => low + low - x,
        }
    }

    #[inline(always)]
    fn run<S: DspSample>(self, s: &mut S, gain: S, samples: &mut [S], bypassed: bool) {
        for sample in samples {
            let y = self.step(s, gain, *sample);
            if !bypassed {
                *sample = y;
            }
        }
    }
}

impl<S: DspSample<Element: DspFloat>> FirstOrderTptFilter<S> {
    /// A filter with the default parameters and no channels yet.
    ///
    /// ```
    /// let f = syrp_dsp_filters::FirstOrderTptFilter::<f32>::new();
    /// assert_eq!(f.cutoff_frequency(), 1_000.0);
    /// ```
    #[must_use]
    pub fn new() -> Self {
        let cutoff = S::splat(S::Element::from_f64(1_000.0));
        Self {
            kind: FirstOrderTptFilterType::default(),
            cutoff,
            sample_rate: 44_100.0,
            gain: one_pole_gain(cutoff, 44_100.0),
            states: Vec::new(),
        }
    }

    /// Selects the response. RT-safe.
    ///
    /// ```
    /// use syrp_dsp_filters::{FirstOrderTptFilter, FirstOrderTptFilterType};
    /// let mut f = FirstOrderTptFilter::<f32>::new();
    /// f.set_type(FirstOrderTptFilterType::HighPass);
    /// assert_eq!(f.filter_type(), FirstOrderTptFilterType::HighPass);
    /// ```
    pub fn set_type(&mut self, kind: FirstOrderTptFilterType) {
        self.kind = kind;
    }

    /// Sets the cutoff in Hz, per lane. RT-safe, at any rate; it costs one `tan` per lane.
    /// The filter uses the nearest frequency between 0.001 Hz and 0.499 of the sample rate.
    ///
    /// ```
    /// let mut f = syrp_dsp_filters::FirstOrderTptFilter::<f32>::new();
    /// f.set_cutoff_frequency(80.0);
    /// assert_eq!(f.cutoff_frequency(), 80.0);
    /// ```
    pub fn set_cutoff_frequency(&mut self, hz: S) {
        self.cutoff = hz;
        self.gain = one_pole_gain(hz, self.sample_rate);
    }

    /// The response in use.
    ///
    /// ```
    /// use syrp_dsp_filters::{FirstOrderTptFilter, FirstOrderTptFilterType};
    /// let f = FirstOrderTptFilter::<f32>::new();
    /// assert_eq!(f.filter_type(), FirstOrderTptFilterType::LowPass);
    /// ```
    #[doc(alias = "getType")]
    #[must_use]
    pub fn filter_type(&self) -> FirstOrderTptFilterType {
        self.kind
    }

    /// The cutoff as it was set, in Hz.
    ///
    /// ```
    /// let f = syrp_dsp_filters::FirstOrderTptFilter::<f64>::new();
    /// assert_eq!(f.cutoff_frequency(), 1_000.0);
    /// ```
    #[must_use]
    pub fn cutoff_frequency(&self) -> S {
        self.cutoff
    }

    /// Filters one sample of `channel`, or of pack `channel` when `S` is a lane pack.
    /// RT-safe. After the last sample of a block, call [`snap_to_zero`](Self::snap_to_zero).
    ///
    /// # Panics
    /// If the filter was not prepared for that channel.
    ///
    /// ```
    /// use syrp_audio_api::ProcessConfig;
    /// use syrp_dsp_core::{DspProcessor, DspSpec};
    /// let mut f = syrp_dsp_filters::FirstOrderTptFilter::<f32>::new();
    /// f.prepare(&DspSpec::new(ProcessConfig::new(48_000.0, 1)?, 1))?;
    /// assert!(f.process_sample(0, 1.0) > 0.06);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[inline]
    pub fn process_sample(&mut self, channel: usize, x: S) -> S {
        self.kind.step(&mut self.states[channel][0], self.gain, x)
    }

    /// Sets every state variable to `value` ([`reset`](DspProcessor::reset) sets them to
    /// zero). RT-safe.
    ///
    /// ```
    /// use syrp_audio_api::ProcessConfig;
    /// use syrp_dsp_core::{DspProcessor, DspSpec};
    /// let mut f = syrp_dsp_filters::FirstOrderTptFilter::<f32>::new();
    /// f.prepare(&DspSpec::new(ProcessConfig::new(48_000.0, 1)?, 1))?;
    /// f.reset_to(0.5);
    /// assert!(f.process_sample(0, 0.5) > 0.4);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn reset_to(&mut self, value: S) {
        self.states.fill([value]);
    }

    /// Sets state variables that have decayed below 1e-20 to zero, which `process` does after
    /// every block. RT-safe.
    ///
    /// ```
    /// syrp_dsp_filters::FirstOrderTptFilter::<f32>::new().snap_to_zero();
    /// ```
    #[doc(alias = "snapToZero")]
    pub fn snap_to_zero(&mut self) {
        self.states.iter_mut().for_each(|s| snap_to_zero(s));
    }
}

impl<S: DspSample<Element: DspFloat>> Default for FirstOrderTptFilter<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S: DspSample<Element: DspFloat>> DspProcessor<S> for FirstOrderTptFilter<S> {
    fn prepare(&mut self, spec: &DspSpec) -> Result<(), DspError> {
        self.states = per_group::<S, _>(spec.channels(), [S::zero()])?;
        self.sample_rate = spec.sample_rate();
        self.set_cutoff_frequency(self.cutoff);
        Ok(())
    }

    fn reset(&mut self) {
        self.states.fill([S::zero()]);
    }

    fn process(&mut self, ctx: &mut ProcessContext<'_, S>) {
        let bypassed = ctx.is_bypassed();
        let (kind, gain) = (self.kind, self.gain);
        process_groups(ctx, self.states.len(), |group, samples| {
            let s = &mut self.states[group];
            dispatch!(Level::detect(), _simd => kind.run(&mut s[0], gain, samples, bypassed),
                scalar => kind.run(&mut s[0], gain, samples, bypassed));
            snap_to_zero(s);
        });
    }
}
