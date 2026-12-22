// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ParamSmoothers`]: ramps between parameter values, as each parameter's spec asks.

use syrp_audio_basics::control::{Linear, Multiplicative, SmoothedValue};
use syrp_plugin_api::{ParamIndex, ParamLayout, ParamSpec, Params, PluginError, Smoothing};

/// `SmoothedValue<f32>` counts its steps exactly up to here.
const MAX_STEPS: f64 = 16_777_216.0;

/// The values a processor works with, smoothed as each parameter's [`Smoothing`] declares.
///
/// A processor owns one. It builds it at the end of `register_params`, where the layout is at
/// hand, sets the sample rate in `prepare`, and on the audio thread calls
/// [`update`](Self::update) once per block (or per change) and then reads values. Parameters
/// without smoothing give their plain value.
///
/// [`Smoothing::Multiplicative`] needs values of one sign, so for a range that touches or
/// crosses zero it becomes a linear ramp of the same length.
/// ```
/// use std::time::Duration;
/// use syrp_plugin_api::{ParamLayout, ParamRange, ParamSpec, Params, Smoothing};
/// use syrp_processors::ParamSmoothers;
/// let mut layout = ParamLayout::new();
/// let gain = ParamSpec::new("gain", "Gain", ParamRange::new(0.0, 1.0));
/// let gain = layout.register(gain.with_smoothing(Smoothing::Linear(Duration::from_millis(4))))?;
/// let mut smoothers = ParamSmoothers::new(&layout)?;
/// smoothers.prepare(1_000.0); // the ramp takes four samples
///
/// let params = Params::new(&layout)?;
/// smoothers.update(&params);
/// params.set(gain, 1.0);
/// smoothers.update(&params);
/// let mut ramp = [0.0; 6];
/// smoothers.fill(gain, &mut ramp);
/// assert_eq!(ramp, [0.25, 0.5, 0.75, 1.0, 1.0, 1.0]);
/// # Ok::<(), syrp_plugin_api::PluginError>(())
/// ```
#[derive(Debug, Clone)]
pub struct ParamSmoothers {
    /// One per parameter, in index order.
    values: Vec<Smoother>,
    /// Whether `update` has run since `prepare`. The first one jumps instead of ramping.
    started: bool,
}

#[derive(Debug, Clone, Copy)]
struct Smoother {
    seconds: f64,
    ramp: Ramp,
}

#[derive(Debug, Clone, Copy)]
enum Ramp {
    None(f32),
    Linear(SmoothedValue<f32, Linear>),
    /// With the ends of the range, which keep a stray value from having the wrong sign.
    Multiplicative(SmoothedValue<f32, Multiplicative>, f32, f32),
}

impl Smoother {
    fn new(spec: &ParamSpec) -> Self {
        let value = spec.default_value() as f32;
        let (start, end) = (spec.range().start() as f32, spec.range().end() as f32);
        let (ramp, time) = match spec.smoothing() {
            Smoothing::Linear(time) => (Ramp::Linear(SmoothedValue::new(value)), time),
            Smoothing::Multiplicative(time) if start > 0.0 || end < 0.0 => {
                let ramp = Ramp::Multiplicative(SmoothedValue::new(value), start, end);
                (ramp, time)
            }
            Smoothing::Multiplicative(time) => (Ramp::Linear(SmoothedValue::new(value)), time),
            _ => (Ramp::None(value), std::time::Duration::ZERO),
        };
        Self {
            seconds: time.as_secs_f64(),
            ramp,
        }
    }

    fn set(&mut self, value: f32, jump: bool) {
        match &mut self.ramp {
            Ramp::None(v) => *v = value,
            Ramp::Linear(v) if jump => v.set_current_and_target(value),
            Ramp::Linear(v) => v.set_target(value),
            Ramp::Multiplicative(v, start, end) => {
                let value = value.max(*start).min(*end);
                if jump {
                    v.set_current_and_target(value);
                } else {
                    v.set_target(value);
                }
            }
        }
    }
}

impl ParamSmoothers {
    /// A smoother for every parameter in `layout`, at its default value. Until
    /// [`prepare`](Self::prepare) sets the sample rate, changes take effect at once.
    /// Fails with [`PluginError::AllocationFailed`] if the memory cannot be reserved.
    /// ```
    /// let layout = syrp_plugin_api::ParamLayout::new();
    /// assert!(syrp_processors::ParamSmoothers::new(&layout).is_ok());
    /// ```
    pub fn new(layout: &ParamLayout) -> Result<Self, PluginError> {
        let mut values = Vec::new();
        let reserved = values.try_reserve_exact(layout.len());
        reserved.map_err(|_| PluginError::AllocationFailed)?;
        values.extend(layout.specs().iter().map(Smoother::new));
        Ok(Self {
            values,
            started: false,
        })
    }

    /// Sets the ramp lengths for `sample_rate`: each declared time, to the nearest whole
    /// sample. Ends all ramps, and makes the next [`update`](Self::update) jump to the values
    /// it finds, so that playback does not start with a sweep. Does not allocate.
    /// ```
    /// # fn f(smoothers: &mut syrp_processors::ParamSmoothers, config: &syrp_audio_api::ProcessConfig) {
    /// smoothers.prepare(config.sample_rate());
    /// # }
    /// ```
    pub fn prepare(&mut self, sample_rate: f64) {
        for smoother in &mut self.values {
            // `as` maps NaN to 0.
            let steps = (smoother.seconds * sample_rate).round().min(MAX_STEPS) as u32;
            match &mut smoother.ramp {
                Ramp::None(_) => {}
                Ramp::Linear(v) => v.reset_steps(steps),
                Ramp::Multiplicative(v, ..) => v.reset_steps(steps),
            }
        }
        self.started = false;
    }

    /// Aims every ramp at the parameter's current value. RT-safe.
    ///
    /// A ramp whose target changes starts afresh from where it is and takes the full time.
    /// ```
    /// # fn f(smoothers: &mut syrp_processors::ParamSmoothers, params: &syrp_plugin_api::Params) {
    /// smoothers.update(params);
    /// # }
    /// ```
    pub fn update(&mut self, params: &Params) {
        for (i, smoother) in self.values.iter_mut().enumerate() {
            if let Some(value) = params.try_get(ParamIndex::new(i as u32)) {
                smoother.set(value, !self.started);
            }
        }
        self.started = true;
    }

    /// Advances parameter `index` by one sample and returns its value there. RT-safe.
    ///
    /// # Panics
    /// If `index` is not in the layout the smoothers were built from.
    /// ```
    /// # fn f(smoothers: &mut syrp_processors::ParamSmoothers, gain: syrp_plugin_api::ParamIndex, audio: &mut [f32]) {
    /// for sample in audio {
    ///     *sample *= smoothers.next(gain);
    /// }
    /// # }
    /// ```
    #[doc(alias = "getNextValue")]
    pub fn next(&mut self, index: ParamIndex) -> f32 {
        match &mut self.values[index.as_usize()].ramp {
            Ramp::None(v) => *v,
            Ramp::Linear(v) => v.next_value(),
            Ramp::Multiplicative(v, ..) => v.next_value(),
        }
    }

    /// Advances parameter `index` by `n` samples and returns its value there. RT-safe.
    ///
    /// # Panics
    /// If `index` is not in the layout the smoothers were built from.
    /// ```
    /// # fn f(smoothers: &mut syrp_processors::ParamSmoothers, cutoff: syrp_plugin_api::ParamIndex) {
    /// let once_per_16_samples = smoothers.skip(cutoff, 16);
    /// # }
    /// ```
    pub fn skip(&mut self, index: ParamIndex, n: u32) -> f32 {
        match &mut self.values[index.as_usize()].ramp {
            Ramp::None(v) => *v,
            Ramp::Linear(v) => v.skip(n),
            Ramp::Multiplicative(v, ..) => v.skip(n),
        }
    }

    /// Writes the next `ramp.len()` values of parameter `index`. RT-safe.
    ///
    /// # Panics
    /// If `index` is not in the layout the smoothers were built from.
    /// ```
    /// # fn f(smoothers: &mut syrp_processors::ParamSmoothers, gain: syrp_plugin_api::ParamIndex) {
    /// let mut ramp = [0.0; 32];
    /// smoothers.fill(gain, &mut ramp);
    /// # }
    /// ```
    pub fn fill(&mut self, index: ParamIndex, ramp: &mut [f32]) {
        match &mut self.values[index.as_usize()].ramp {
            Ramp::None(v) => ramp.fill(*v),
            Ramp::Linear(v) => ramp.fill_with(|| v.next_value()),
            Ramp::Multiplicative(v, ..) => ramp.fill_with(|| v.next_value()),
        }
    }

    /// Whether parameter `index` is still on its way to a new value. RT-safe.
    ///
    /// # Panics
    /// If `index` is not in the layout the smoothers were built from.
    /// ```
    /// # fn f(smoothers: &syrp_processors::ParamSmoothers, cutoff: syrp_plugin_api::ParamIndex) {
    /// if smoothers.is_smoothing(cutoff) { println!("update the coefficients"); }
    /// # }
    /// ```
    #[must_use]
    pub fn is_smoothing(&self, index: ParamIndex) -> bool {
        match &self.values[index.as_usize()].ramp {
            Ramp::None(_) => false,
            Ramp::Linear(v) => v.is_smoothing(),
            Ramp::Multiplicative(v, ..) => v.is_smoothing(),
        }
    }
}
