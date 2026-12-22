// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The state-variable structure and [`StateVariableTptFilter`].

use syrp_dsp_core::{DspError, DspFloat, DspProcessor, DspSample, DspSpec, ProcessContext};
use syrp_simd::{Level, dispatch};

use super::warp_lanes;
use crate::BUTTERWORTH_Q;
use crate::lanes::{per_group, process_groups, snap_to_zero};

/// The gains of a state-variable filter with cutoff `g = tan(π f / fs)` and damping `1 / Q`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Gains<S> {
    pub g: S,
    pub damping: S,
    /// `1 / (1 + damping g + g²)`: solves the loop without a delay.
    pub h: S,
}

impl<S: DspSample> Gains<S> {
    #[inline(always)]
    pub fn new(g: S, damping: S) -> Self {
        let h = S::one() / (S::one() + g * (damping + g));
        Self { g, damping, h }
    }
}

/// What one step of the structure gives: `1/D`, `s/D` and `s²/D` with
/// `D = s² + damping s + 1`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Outputs<S> {
    pub low: S,
    pub band: S,
    pub high: S,
}

/// The two integrators' state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Integrators<S>(pub [S; 2]);

impl<S: DspSample> Integrators<S> {
    #[inline(always)]
    pub fn zero() -> Self {
        Self([S::zero(); 2])
    }

    #[inline(always)]
    pub fn step(&mut self, c: &Gains<S>, x: S) -> Outputs<S> {
        let [s1, s2] = self.0;
        let high = (x - s1 * (c.damping + c.g) - s2) * c.h;
        let v1 = high * c.g;
        let band = v1 + s1;
        let v2 = band * c.g;
        let low = v2 + s2;
        self.0 = [band + v1, low + v2];
        Outputs { low, band, high }
    }
}

/// Which output of a state-variable filter to use.
///
/// ```
/// use syrp_dsp_filters::StateVariableTptFilterType;
/// assert_eq!(StateVariableTptFilterType::default(), StateVariableTptFilterType::LowPass);
/// ```
#[doc(alias = "StateVariableTPTFilterType")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum StateVariableTptFilterType {
    /// 12 dB per octave above the cutoff, unit gain at DC.
    #[default]
    LowPass,
    /// 6 dB per octave on both sides. The gain at the cutoff equals the resonance; divide by
    /// it for a 0 dB peak.
    BandPass,
    /// 12 dB per octave below the cutoff, unit gain at Nyquist.
    HighPass,
}

impl StateVariableTptFilterType {
    #[inline(always)]
    pub(crate) fn pick<S>(self, y: Outputs<S>) -> S {
        match self {
            Self::LowPass => y.low,
            Self::BandPass => y.band,
            Self::HighPass => y.high,
        }
    }
}

/// A second-order state-variable filter with topology-preserving integrators (JUCE's
/// `dsp::StateVariableTPTFilter`), safe to modulate at audio rate.
///
/// It filters any number of channels: [`prepare`](DspProcessor::prepare) sizes the state.
/// `S` sets how many channels run at once, and channel `c` is lane `c % LANES` of pack
/// `c / LANES`. With a lane pack, the cutoff and the resonance can differ per lane, so one
/// `StateVariableTptFilter<F32x8>` can serve eight voices.
///
/// Defaults: low-pass, 1 kHz, resonance `1/√2`, 44.1 kHz until prepared. While bypassed it
/// outputs its input and keeps its state running.
///
/// ```
/// use syrp_audio_api::{AudioBlockMut, ProcessConfig};
/// use syrp_dsp_core::{DspProcessor, DspSpec, ProcessContext};
/// use syrp_dsp_filters::{StateVariableTptFilter, StateVariableTptFilterType};
/// let mut f = StateVariableTptFilter::<f32>::new();
/// f.prepare(&DspSpec::new(ProcessConfig::new(48_000.0, 64)?, 2))?;
/// f.set_type(StateVariableTptFilterType::HighPass);
/// f.set_cutoff_frequency(5_000.0);
/// let mut data = [1.0_f32; 2 * 64];
/// f.process(&mut ProcessContext::replacing(AudioBlockMut::new(&mut data, 2, 64, 64)?));
/// assert!(data[0] > 0.5 && data[63].abs() < 1e-3); // DC is removed
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[doc(alias = "dsp::StateVariableTPTFilter")]
#[derive(Debug, Clone)]
pub struct StateVariableTptFilter<S> {
    kind: StateVariableTptFilterType,
    cutoff: S,
    resonance: S,
    sample_rate: f64,
    gains: Gains<S>,
    states: Vec<Integrators<S>>,
}

impl<S: DspSample<Element: DspFloat>> StateVariableTptFilter<S> {
    /// A filter with the default parameters and no channels yet.
    ///
    /// ```
    /// let f = syrp_dsp_filters::StateVariableTptFilter::<f32>::new();
    /// assert_eq!(f.cutoff_frequency(), 1_000.0);
    /// ```
    #[must_use]
    pub fn new() -> Self {
        let mut f = Self {
            kind: StateVariableTptFilterType::default(),
            cutoff: S::splat(S::Element::from_f64(1_000.0)),
            resonance: S::splat(S::Element::from_f64(BUTTERWORTH_Q)),
            sample_rate: 44_100.0,
            gains: Gains::new(S::one(), S::one()),
            states: Vec::new(),
        };
        f.update();
        f
    }

    fn update(&mut self) {
        // Without a positive damping the filter would grow without bound.
        let q = self.resonance.max(S::splat(S::Element::from_f64(1e-3)));
        self.gains = Gains::new(warp_lanes(self.cutoff, self.sample_rate), S::one() / q);
    }

    /// Selects the response. RT-safe.
    ///
    /// ```
    /// use syrp_dsp_filters::{StateVariableTptFilter, StateVariableTptFilterType};
    /// let mut f = StateVariableTptFilter::<f32>::new();
    /// f.set_type(StateVariableTptFilterType::BandPass);
    /// assert_eq!(f.filter_type(), StateVariableTptFilterType::BandPass);
    /// ```
    pub fn set_type(&mut self, kind: StateVariableTptFilterType) {
        self.kind = kind;
    }

    /// Sets the cutoff in Hz, per lane. RT-safe, at any rate; it costs one `tan` per lane.
    /// The filter uses the nearest frequency between 0.001 Hz and 0.499 of the sample rate.
    ///
    /// ```
    /// use syrp_dsp_filters::StateVariableTptFilter;
    /// use syrp_simd::F32x4;
    /// let mut f = StateVariableTptFilter::<F32x4>::new();
    /// f.set_cutoff_frequency(F32x4::from_array([100.0, 200.0, 400.0, 800.0]));
    /// assert_eq!(f.cutoff_frequency().lane(2), 400.0);
    /// ```
    pub fn set_cutoff_frequency(&mut self, hz: S) {
        self.cutoff = hz;
        self.update();
    }

    /// Sets the resonance (the Q), per lane. RT-safe, at any rate. `1/√2` gives a flat
    /// passband; higher values peak at the cutoff. Values below 0.001 count as 0.001.
    ///
    /// ```
    /// let mut f = syrp_dsp_filters::StateVariableTptFilter::<f64>::new();
    /// f.set_resonance(4.0);
    /// assert_eq!(f.resonance(), 4.0);
    /// ```
    pub fn set_resonance(&mut self, q: S) {
        self.resonance = q;
        self.update();
    }

    /// The response in use.
    ///
    /// ```
    /// use syrp_dsp_filters::{StateVariableTptFilter, StateVariableTptFilterType};
    /// let f = StateVariableTptFilter::<f32>::new();
    /// assert_eq!(f.filter_type(), StateVariableTptFilterType::LowPass);
    /// ```
    #[doc(alias = "getType")]
    #[must_use]
    pub fn filter_type(&self) -> StateVariableTptFilterType {
        self.kind
    }

    /// The cutoff as it was set, in Hz.
    ///
    /// ```
    /// let f = syrp_dsp_filters::StateVariableTptFilter::<f64>::new();
    /// assert_eq!(f.cutoff_frequency(), 1_000.0);
    /// ```
    #[must_use]
    pub fn cutoff_frequency(&self) -> S {
        self.cutoff
    }

    /// The resonance as it was set.
    ///
    /// ```
    /// let f = syrp_dsp_filters::StateVariableTptFilter::<f64>::new();
    /// assert_eq!(f.resonance(), syrp_dsp_filters::BUTTERWORTH_Q);
    /// ```
    #[must_use]
    pub fn resonance(&self) -> S {
        self.resonance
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
    /// let mut f = syrp_dsp_filters::StateVariableTptFilter::<f32>::new();
    /// f.prepare(&DspSpec::new(ProcessConfig::new(48_000.0, 1)?, 2))?;
    /// let y = f.process_sample(1, 1.0);
    /// assert!(y > 0.0 && y < 0.01);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[inline]
    pub fn process_sample(&mut self, channel: usize, x: S) -> S {
        self.kind.pick(self.states[channel].step(&self.gains, x))
    }

    /// Sets every state variable to `value` ([`reset`](DspProcessor::reset) sets them to
    /// zero). RT-safe.
    ///
    /// ```
    /// use syrp_audio_api::ProcessConfig;
    /// use syrp_dsp_core::{DspProcessor, DspSpec};
    /// let mut f = syrp_dsp_filters::StateVariableTptFilter::<f32>::new();
    /// f.prepare(&DspSpec::new(ProcessConfig::new(48_000.0, 1)?, 1))?;
    /// f.reset_to(0.5);
    /// assert!(f.process_sample(0, 0.5) > 0.4);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn reset_to(&mut self, value: S) {
        self.states.fill(Integrators([value; 2]));
    }

    /// Sets state variables that have decayed below 1e-20 to zero, which `process` does after
    /// every block. RT-safe.
    ///
    /// ```
    /// syrp_dsp_filters::StateVariableTptFilter::<f32>::new().snap_to_zero();
    /// ```
    #[doc(alias = "snapToZero")]
    pub fn snap_to_zero(&mut self) {
        self.states.iter_mut().for_each(|s| snap_to_zero(&mut s.0));
    }
}

impl<S: DspSample<Element: DspFloat>> Default for StateVariableTptFilter<S> {
    fn default() -> Self {
        Self::new()
    }
}

/// Runs `samples` through one state-variable filter in place. When `bypassed`, only the state
/// changes.
#[inline(always)]
pub(crate) fn run_block<S: DspSample<Element: DspFloat>>(
    state: &mut Integrators<S>,
    gains: &Gains<S>,
    kind: StateVariableTptFilterType,
    samples: &mut [S],
    bypassed: bool,
) {
    #[inline(always)]
    fn run<S: DspSample>(
        state: &mut Integrators<S>,
        gains: &Gains<S>,
        kind: StateVariableTptFilterType,
        samples: &mut [S],
        bypassed: bool,
    ) {
        for sample in samples {
            let y = kind.pick(state.step(gains, *sample));
            if !bypassed {
                *sample = y;
            }
        }
    }
    dispatch!(Level::detect(), _simd => run(state, gains, kind, samples, bypassed),
        scalar => run(state, gains, kind, samples, bypassed));
    snap_to_zero(&mut state.0);
}

impl<S: DspSample<Element: DspFloat>> DspProcessor<S> for StateVariableTptFilter<S> {
    fn prepare(&mut self, spec: &DspSpec) -> Result<(), DspError> {
        self.states = per_group::<S, _>(spec.channels(), Integrators::zero())?;
        self.sample_rate = spec.sample_rate();
        self.update();
        Ok(())
    }

    fn reset(&mut self) {
        self.states.fill(Integrators::zero());
    }

    fn process(&mut self, ctx: &mut ProcessContext<'_, S>) {
        let bypassed = ctx.is_bypassed();
        let (gains, kind) = (&self.gains, self.kind);
        process_groups(ctx, self.states.len(), |group, samples| {
            run_block(&mut self.states[group], gains, kind, samples, bypassed);
        });
    }
}
