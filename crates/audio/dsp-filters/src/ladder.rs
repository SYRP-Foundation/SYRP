// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`LadderFilter`], a saturating four-pole ladder.

use syrp_dsp_core::{
    DspError, DspFloat, DspProcessor, DspSample, DspSpec, FastMathApproximations, ProcessContext,
};
use syrp_simd::{Level, dispatch};

use crate::lanes::{per_group, process_groups, snap_to_zero};
use crate::tpt::{one_pole, one_pole_gain};

/// The time a parameter change takes to arrive, in seconds.
const SMOOTHING: f64 = 0.05;

/// The response of a [`LadderFilter`]: low-pass, high-pass or band-pass, 12 or 24 dB per
/// octave (6 or 12 dB on each side for the band-passes).
///
/// ```
/// use syrp_dsp_filters::LadderFilterMode;
/// assert_eq!(LadderFilterMode::default(), LadderFilterMode::Lpf12);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum LadderFilterMode {
    /// Low-pass, 12 dB per octave.
    #[doc(alias = "LPF12")]
    #[default]
    Lpf12,
    /// High-pass, 12 dB per octave.
    #[doc(alias = "HPF12")]
    Hpf12,
    /// Band-pass, 6 dB per octave on each side.
    #[doc(alias = "BPF12")]
    Bpf12,
    /// Low-pass, 24 dB per octave.
    #[doc(alias = "LPF24")]
    Lpf24,
    /// High-pass, 24 dB per octave.
    #[doc(alias = "HPF24")]
    Hpf24,
    /// Band-pass, 12 dB per octave on each side.
    #[doc(alias = "BPF24")]
    Bpf24,
}

impl LadderFilterMode {
    /// How much of the ladder's input and of each of its four stages to add up. With
    /// `L = 1/(1 + s)` per stage, `1 - L = s/(1 + s)`, so binomials of `L` give the
    /// high-passes and band-passes.
    fn mix(self) -> [f64; 5] {
        match self {
            Self::Lpf12 => [0.0, 0.0, 1.0, 0.0, 0.0],
            Self::Hpf12 => [1.0, -2.0, 1.0, 0.0, 0.0],
            Self::Bpf12 => [0.0, 2.0, -2.0, 0.0, 0.0],
            Self::Lpf24 => [0.0, 0.0, 0.0, 0.0, 1.0],
            Self::Hpf24 => [1.0, -4.0, 6.0, -4.0, 1.0],
            Self::Bpf24 => [0.0, 0.0, 4.0, -8.0, 4.0],
        }
    }
}

/// A value on its way to a target in equal steps.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Ramp<S> {
    value: S,
    target: S,
    step: S,
    left: u32,
}

impl<S: DspSample<Element: DspFloat>> Ramp<S> {
    fn at(value: S) -> Self {
        Self {
            value,
            target: value,
            step: S::zero(),
            left: 0,
        }
    }

    fn aim(&mut self, target: S, steps: u32) {
        if steps == 0 {
            *self = Self::at(target);
        } else {
            let steps_s = S::splat(S::Element::from_f64(steps.into()));
            self.step = (target - self.value) / steps_s;
            self.target = target;
            self.left = steps;
        }
    }

    #[inline(always)]
    fn next(&mut self) -> S {
        if self.left > 0 {
            self.left -= 1;
            self.value = if self.left == 0 {
                self.target
            } else {
                self.value + self.step
            };
        }
        self.value
    }
}

/// Everything one pack of channels needs, so that packs can run one after another.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Ladder<S> {
    s: [S; 4],
    /// Per stage, `g / (1 + g)`.
    gain: Ramp<S>,
    /// 0 to 4; the loop oscillates at 4.
    feedback: Ramp<S>,
}

/// What every sample of a block uses unsmoothed.
#[derive(Debug, Clone, Copy)]
struct Shape<S> {
    mix: [S; 5],
    drive: S,
}

impl<S: DspSample<Element: DspFloat>> Ladder<S> {
    #[inline(always)]
    fn step(&mut self, shape: &Shape<S>, x: S) -> S {
        let (g, k) = (self.gain.next(), self.feedback.next());
        let rest = S::one() - g;
        let [s1, s2, s3, s4] = self.s;
        // The last stage's output is `g⁴ u + held`; solving `u = x - k (g⁴ u + held)` closes
        // the loop without a delay, so the cutoff and resonance stay in tune.
        let held = (((s1 * g + s2) * g + s3) * g + s4) * rest;
        let g2 = g * g;
        let u = (x - k * held) / (S::one() + k * g2 * g2);
        let five = S::splat(S::Element::from_f64(5.0));
        let driven = (u * shape.drive).min(five).max(-five);
        let u = FastMathApproximations::tanh(driven) / shape.drive;
        let mut y = u * shape.mix[0];
        let mut stage = u;
        for (s, &mix) in self.s.iter_mut().zip(&shape.mix[1..]) {
            stage = one_pole(s, g, stage);
            y += stage * mix;
        }
        y
    }

    #[inline(always)]
    fn run(&mut self, shape: &Shape<S>, samples: &mut [S], bypassed: bool) {
        for sample in samples {
            let y = self.step(shape, *sample);
            if !bypassed {
                *sample = y;
            }
        }
    }
}

/// A multimode ladder filter in the style of the Moog four-pole (JUCE's
/// `dsp::LadderFilter`): four one-pole low-passes in a row with global feedback and a
/// saturating input.
///
/// The structure is Zavalishin's topology-preserving ladder, solved without a delay in the
/// loop. The input stage saturates as `tanh(drive x) / drive`: quiet signals pass unchanged
/// whatever the drive, and more drive clips earlier, at `1 / drive`. As in the analogue
/// circuit, resonance lowers the passband of the low-passes, by a factor of up to 5.
///
/// Cutoff and resonance changes glide over 50 ms. [`prepare`](DspProcessor::prepare) and
/// [`reset`](DspProcessor::reset) end the glide at once. Channels, lanes, bypass and the cutoff
/// range work as in [`StateVariableTptFilter`](crate::StateVariableTptFilter). Defaults:
/// [`Lpf12`](LadderFilterMode::Lpf12), 200 Hz, no resonance, drive 1, enabled.
///
/// ```
/// use syrp_audio_api::{AudioBlockMut, ProcessConfig};
/// use syrp_dsp_core::{DspProcessor, DspSpec, ProcessContext};
/// use syrp_dsp_filters::{LadderFilter, LadderFilterMode};
/// let mut f = LadderFilter::<f32>::new();
/// f.set_mode(LadderFilterMode::Lpf24);
/// f.set_cutoff_frequency_hz(1_000.0);
/// f.set_resonance(0.7);
/// f.set_drive(2.0);
/// f.prepare(&DspSpec::new(ProcessConfig::new(48_000.0, 512)?, 1))?;
/// let mut data = [0.5_f32; 512];
/// f.process(&mut ProcessContext::replacing(AudioBlockMut::new(&mut data, 1, 512, 512)?));
/// assert!(data.iter().all(|y| y.abs() < 0.5));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[doc(alias = "dsp::LadderFilter")]
#[derive(Debug, Clone)]
pub struct LadderFilter<S> {
    mode: LadderFilterMode,
    cutoff: S,
    resonance: S,
    drive: S,
    enabled: bool,
    sample_rate: f64,
    states: Vec<Ladder<S>>,
}

impl<S: DspSample<Element: DspFloat>> LadderFilter<S> {
    /// A filter with the default parameters and no channels yet.
    ///
    /// ```
    /// use syrp_dsp_filters::{LadderFilter, LadderFilterMode};
    /// let f = LadderFilter::<f32>::new();
    /// assert_eq!((f.mode(), f.is_enabled()), (LadderFilterMode::Lpf12, true));
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self {
            mode: LadderFilterMode::default(),
            cutoff: S::splat(S::Element::from_f64(200.0)),
            resonance: S::zero(),
            drive: S::one(),
            enabled: true,
            sample_rate: 44_100.0,
            states: Vec::new(),
        }
    }

    fn smoothing_steps(&self) -> u32 {
        (SMOOTHING * self.sample_rate) as u32
    }

    fn feedback(&self) -> S {
        self.resonance * S::splat(S::Element::from_f64(4.0))
    }

    /// Selects the response. RT-safe; the switch is immediate.
    ///
    /// ```
    /// use syrp_dsp_filters::{LadderFilter, LadderFilterMode};
    /// let mut f = LadderFilter::<f32>::new();
    /// f.set_mode(LadderFilterMode::Bpf24);
    /// assert_eq!(f.mode(), LadderFilterMode::Bpf24);
    /// ```
    pub fn set_mode(&mut self, mode: LadderFilterMode) {
        self.mode = mode;
    }

    /// Sets the cutoff in Hz, per lane, which glides there. RT-safe. The filter uses the
    /// nearest frequency between 0.001 Hz and 0.499 of the sample rate.
    ///
    /// ```
    /// let mut f = syrp_dsp_filters::LadderFilter::<f32>::new();
    /// f.set_cutoff_frequency_hz(900.0);
    /// assert_eq!(f.cutoff_frequency_hz(), 900.0);
    /// ```
    pub fn set_cutoff_frequency_hz(&mut self, hz: S) {
        self.cutoff = hz;
        let (gain, steps) = (one_pole_gain(hz, self.sample_rate), self.smoothing_steps());
        self.states.iter_mut().for_each(|s| s.gain.aim(gain, steps));
    }

    /// Sets the resonance, per lane, from 0 (none) to 1 (the edge of self-oscillation); it
    /// glides there. Values outside that range are held to it. RT-safe.
    ///
    /// ```
    /// let mut f = syrp_dsp_filters::LadderFilter::<f32>::new();
    /// f.set_resonance(1.5);
    /// assert_eq!(f.resonance(), 1.0);
    /// ```
    pub fn set_resonance(&mut self, resonance: S) {
        self.resonance = resonance.max(S::zero()).min(S::one());
        let (feedback, steps) = (self.feedback(), self.smoothing_steps());
        let states = self.states.iter_mut();
        states.for_each(|s| s.feedback.aim(feedback, steps));
    }

    /// Sets the drive, per lane: how hard the input stage saturates, 1 or more. Lower values
    /// count as 1. RT-safe; the change is immediate.
    ///
    /// ```
    /// let mut f = syrp_dsp_filters::LadderFilter::<f32>::new();
    /// f.set_drive(0.0);
    /// assert_eq!(f.drive(), 1.0);
    /// ```
    pub fn set_drive(&mut self, drive: S) {
        self.drive = drive.max(S::one());
    }

    /// Turns the filter on or off. When off, audio passes through while the state keeps
    /// running. RT-safe.
    ///
    /// ```
    /// let mut f = syrp_dsp_filters::LadderFilter::<f32>::new();
    /// f.set_enabled(false);
    /// assert!(!f.is_enabled());
    /// ```
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// The response in use.
    ///
    /// ```
    /// use syrp_dsp_filters::{LadderFilter, LadderFilterMode};
    /// assert_eq!(LadderFilter::<f32>::new().mode(), LadderFilterMode::Lpf12);
    /// ```
    #[must_use]
    pub fn mode(&self) -> LadderFilterMode {
        self.mode
    }

    /// The cutoff as it was set, in Hz.
    ///
    /// ```
    /// assert_eq!(syrp_dsp_filters::LadderFilter::<f32>::new().cutoff_frequency_hz(), 200.0);
    /// ```
    #[must_use]
    pub fn cutoff_frequency_hz(&self) -> S {
        self.cutoff
    }

    /// The resonance, 0 to 1.
    ///
    /// ```
    /// assert_eq!(syrp_dsp_filters::LadderFilter::<f32>::new().resonance(), 0.0);
    /// ```
    #[must_use]
    pub fn resonance(&self) -> S {
        self.resonance
    }

    /// The drive, at least 1.
    ///
    /// ```
    /// assert_eq!(syrp_dsp_filters::LadderFilter::<f32>::new().drive(), 1.0);
    /// ```
    #[must_use]
    pub fn drive(&self) -> S {
        self.drive
    }

    /// Whether the filter is on.
    ///
    /// ```
    /// assert!(syrp_dsp_filters::LadderFilter::<f32>::new().is_enabled());
    /// ```
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }
}

impl<S: DspSample<Element: DspFloat>> Default for LadderFilter<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S: DspSample<Element: DspFloat>> DspProcessor<S> for LadderFilter<S> {
    fn prepare(&mut self, spec: &DspSpec) -> Result<(), DspError> {
        let ladder = Ladder {
            s: [S::zero(); 4],
            gain: Ramp::at(one_pole_gain(self.cutoff, spec.sample_rate())),
            feedback: Ramp::at(self.feedback()),
        };
        self.states = per_group::<S, _>(spec.channels(), ladder)?;
        self.sample_rate = spec.sample_rate();
        Ok(())
    }

    fn reset(&mut self) {
        for state in &mut self.states {
            state.s = [S::zero(); 4];
            state.gain = Ramp::at(state.gain.target);
            state.feedback = Ramp::at(state.feedback.target);
        }
    }

    fn process(&mut self, ctx: &mut ProcessContext<'_, S>) {
        let bypassed = ctx.is_bypassed() || !self.enabled;
        let shape = Shape {
            mix: self.mode.mix().map(|m| S::splat(S::Element::from_f64(m))),
            drive: self.drive,
        };
        process_groups(ctx, self.states.len(), |group, samples| {
            let s = &mut self.states[group];
            dispatch!(Level::detect(), _simd => s.run(&shape, samples, bypassed),
                scalar => s.run(&shape, samples, bypassed));
            snap_to_zero(&mut s.s);
        });
    }
}
