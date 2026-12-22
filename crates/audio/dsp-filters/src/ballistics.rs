// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`BallisticsFilter`], an envelope follower.

use syrp_dsp_core::{DspError, DspFloat, DspProcessor, DspSample, DspSpec, ProcessContext};
use syrp_simd::{Level, dispatch};

use crate::lanes::{per_group, process_groups, snap_to_zero};

/// What a [`BallisticsFilter`] measures.
///
/// ```
/// use syrp_dsp_filters::BallisticsLevelType;
/// assert_eq!(BallisticsLevelType::default(), BallisticsLevelType::Peak);
/// ```
#[doc(alias = "BallisticsFilterLevelCalculationType")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum BallisticsLevelType {
    /// The rectified signal, smoothed.
    #[doc(alias = "peak")]
    #[default]
    Peak,
    /// The square root of the smoothed squared signal.
    #[doc(alias = "RMS")]
    Rms,
}

/// An envelope follower with separate attack and release times (JUCE's
/// `dsp::BallisticsFilter`), the level detector of compressors and gates.
///
/// The output is a one-pole smoothing of the level: the attack time applies while the level is
/// above the envelope and the release time otherwise. Both are time constants: after a step,
/// the envelope has covered `1 - 1/e` (63.2 %) of the distance when the time has passed. In
/// [`Rms`](BallisticsLevelType::Rms) mode that holds for the squared level.
///
/// Channels and lanes work as in
/// [`StateVariableTptFilter`](crate::StateVariableTptFilter); while bypassed the input passes
/// through and the envelope keeps running. Defaults: peak, 1 ms attack, 100 ms release,
/// 44.1 kHz until prepared.
///
/// ```
/// use syrp_audio_api::ProcessConfig;
/// use syrp_dsp_core::{DspProcessor, DspSpec};
/// let mut envelope = syrp_dsp_filters::BallisticsFilter::<f32>::new();
/// envelope.prepare(&DspSpec::new(ProcessConfig::new(48_000.0, 64)?, 1))?;
/// envelope.set_attack_time(1.0);
/// let level = (0..48).map(|_| envelope.process_sample(0, -0.5)).last().unwrap();
/// assert!((level - 0.5 * 0.632).abs() < 1e-3); // one time constant
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[doc(alias = "dsp::BallisticsFilter")]
#[derive(Debug, Clone)]
pub struct BallisticsFilter<S> {
    kind: BallisticsLevelType,
    attack_ms: S,
    release_ms: S,
    sample_rate: f64,
    smoothing: Smoothing<S>,
    /// The envelope (squared for RMS), one per pack of channels.
    states: Vec<[S; 1]>,
}

/// How much of the envelope is kept per sample.
#[derive(Debug, Clone, Copy)]
struct Smoothing<S> {
    attack: S,
    release: S,
}

/// The part of the distance left after one sample: `exp(-1 / (time * rate))` per lane. Times
/// below 0.001 ms, and NaN, follow the level at once.
fn keep<S: DspSample<Element: DspFloat>>(ms: S, sample_rate: f64) -> S {
    S::from_fn(|l| {
        let ms = ms.extract(l).to_f64();
        S::Element::from_f64(if ms >= 1e-3 {
            (-1_000.0 / (ms * sample_rate)).exp()
        } else {
            0.0
        })
    })
}

impl BallisticsLevelType {
    #[inline(always)]
    fn step<S: DspSample>(self, state: &mut S, c: &Smoothing<S>, x: S) -> S {
        let level = match self {
            Self::Peak => x.abs(),
            Self::Rms => x * x,
        };
        let keep = S::select(level.simd_gt(*state), c.attack, c.release);
        *state = level + keep * (*state - level);
        match self {
            Self::Peak => *state,
            Self::Rms => state.sqrt(),
        }
    }

    #[inline(always)]
    fn run<S: DspSample>(self, state: &mut S, c: &Smoothing<S>, samples: &mut [S], bypassed: bool) {
        for sample in samples {
            let y = self.step(state, c, *sample);
            if !bypassed {
                *sample = y;
            }
        }
    }
}

impl<S: DspSample<Element: DspFloat>> BallisticsFilter<S> {
    /// A filter with the default parameters and no channels yet.
    ///
    /// ```
    /// use syrp_dsp_filters::{BallisticsFilter, BallisticsLevelType};
    /// assert_eq!(BallisticsFilter::<f32>::new().level_type(), BallisticsLevelType::Peak);
    /// ```
    #[must_use]
    pub fn new() -> Self {
        let ms = |t| S::splat(S::Element::from_f64(t));
        let mut f = Self {
            kind: BallisticsLevelType::default(),
            attack_ms: ms(1.0),
            release_ms: ms(100.0),
            sample_rate: 44_100.0,
            smoothing: Smoothing {
                attack: S::zero(),
                release: S::zero(),
            },
            states: Vec::new(),
        };
        f.update();
        f
    }

    fn update(&mut self) {
        self.smoothing = Smoothing {
            attack: keep(self.attack_ms, self.sample_rate),
            release: keep(self.release_ms, self.sample_rate),
        };
    }

    /// Sets the attack time in milliseconds, per lane. Below 0.001 ms the envelope rises at
    /// once. RT-safe; it costs one `exp` per lane.
    ///
    /// ```
    /// let mut f = syrp_dsp_filters::BallisticsFilter::<f32>::new();
    /// f.set_attack_time(20.0);
    /// assert_eq!(f.attack_time(), 20.0);
    /// ```
    pub fn set_attack_time(&mut self, ms: S) {
        self.attack_ms = ms;
        self.update();
    }

    /// Sets the release time in milliseconds, per lane. Below 0.001 ms the envelope falls at
    /// once. RT-safe; it costs one `exp` per lane.
    ///
    /// ```
    /// let mut f = syrp_dsp_filters::BallisticsFilter::<f32>::new();
    /// f.set_release_time(250.0);
    /// assert_eq!(f.release_time(), 250.0);
    /// ```
    pub fn set_release_time(&mut self, ms: S) {
        self.release_ms = ms;
        self.update();
    }

    /// Selects what is measured. RT-safe. The state means something else in the other mode,
    /// so call [`reset`](DspProcessor::reset) after a change.
    ///
    /// ```
    /// use syrp_dsp_filters::{BallisticsFilter, BallisticsLevelType};
    /// let mut f = BallisticsFilter::<f32>::new();
    /// f.set_level_calculation_type(BallisticsLevelType::Rms);
    /// assert_eq!(f.level_type(), BallisticsLevelType::Rms);
    /// ```
    pub fn set_level_calculation_type(&mut self, kind: BallisticsLevelType) {
        self.kind = kind;
    }

    /// The attack time in milliseconds.
    ///
    /// ```
    /// assert_eq!(syrp_dsp_filters::BallisticsFilter::<f32>::new().attack_time(), 1.0);
    /// ```
    #[must_use]
    pub fn attack_time(&self) -> S {
        self.attack_ms
    }

    /// The release time in milliseconds.
    ///
    /// ```
    /// assert_eq!(syrp_dsp_filters::BallisticsFilter::<f32>::new().release_time(), 100.0);
    /// ```
    #[must_use]
    pub fn release_time(&self) -> S {
        self.release_ms
    }

    /// What is measured.
    ///
    /// ```
    /// use syrp_dsp_filters::{BallisticsFilter, BallisticsLevelType};
    /// assert_eq!(BallisticsFilter::<f32>::new().level_type(), BallisticsLevelType::Peak);
    /// ```
    #[must_use]
    pub fn level_type(&self) -> BallisticsLevelType {
        self.kind
    }

    /// Sets every envelope to `level` ([`reset`](DspProcessor::reset) sets them to zero).
    /// RT-safe.
    ///
    /// ```
    /// use syrp_audio_api::ProcessConfig;
    /// use syrp_dsp_core::{DspProcessor, DspSpec};
    /// let mut f = syrp_dsp_filters::BallisticsFilter::<f32>::new();
    /// f.prepare(&DspSpec::new(ProcessConfig::new(48_000.0, 1)?, 1))?;
    /// f.reset_to(0.5);
    /// assert!(f.process_sample(0, 0.0) > 0.49); // a slow release from 0.5
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn reset_to(&mut self, level: S) {
        let state = match self.kind {
            BallisticsLevelType::Peak => level,
            BallisticsLevelType::Rms => level * level,
        };
        self.states.fill([state]);
    }

    /// The envelope after one more sample of `channel`, or of pack `channel` when `S` is a
    /// lane pack. RT-safe. After the last sample of a block, call
    /// [`snap_to_zero`](Self::snap_to_zero).
    ///
    /// # Panics
    /// If the filter was not prepared for that channel.
    ///
    /// ```
    /// use syrp_audio_api::ProcessConfig;
    /// use syrp_dsp_core::{DspProcessor, DspSpec};
    /// let mut f = syrp_dsp_filters::BallisticsFilter::<f32>::new();
    /// f.set_attack_time(0.0);
    /// f.prepare(&DspSpec::new(ProcessConfig::new(48_000.0, 1)?, 1))?;
    /// assert_eq!(f.process_sample(0, -0.75), 0.75);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[inline]
    pub fn process_sample(&mut self, channel: usize, x: S) -> S {
        self.kind
            .step(&mut self.states[channel][0], &self.smoothing, x)
    }

    /// Sets envelopes that have decayed below 1e-20 to zero, which `process` does after every
    /// block. RT-safe.
    ///
    /// ```
    /// syrp_dsp_filters::BallisticsFilter::<f32>::new().snap_to_zero();
    /// ```
    #[doc(alias = "snapToZero")]
    pub fn snap_to_zero(&mut self) {
        self.states.iter_mut().for_each(|s| snap_to_zero(s));
    }
}

impl<S: DspSample<Element: DspFloat>> Default for BallisticsFilter<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S: DspSample<Element: DspFloat>> DspProcessor<S> for BallisticsFilter<S> {
    fn prepare(&mut self, spec: &DspSpec) -> Result<(), DspError> {
        self.states = per_group::<S, _>(spec.channels(), [S::zero()])?;
        self.sample_rate = spec.sample_rate();
        self.update();
        Ok(())
    }

    fn reset(&mut self) {
        self.states.fill([S::zero()]);
    }

    fn process(&mut self, ctx: &mut ProcessContext<'_, S>) {
        let bypassed = ctx.is_bypassed();
        let (kind, c) = (self.kind, &self.smoothing);
        process_groups(ctx, self.states.len(), |group, samples| {
            let s = &mut self.states[group];
            dispatch!(Level::detect(), _simd => kind.run(&mut s[0], c, samples, bypassed),
                scalar => kind.run(&mut s[0], c, samples, bypassed));
            snap_to_zero(s);
        });
    }
}
