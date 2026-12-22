// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! A stereo room [`Reverb`] (spec WP-2.1-16 B4).
//!
//! **Design source.** JUCE documents its `Reverb` as based on the technique and tunings of
//! Freeverb, Jezar at Dreampoint's public-domain design. This module is written from public
//! descriptions of Freeverb, chiefly Julius O. Smith's *Physical Audio Signal Processing*
//! (<https://ccrma.stanford.edu/~jos/pasp/Freeverb.html>). Each side runs eight parallel
//! comb filters with a one-pole low-pass in the feedback path, then four allpass sections in
//! series; the right side's delays are slightly longer. Both sides hear the sum of the inputs.
//!
//! Syrp's choices where that description and JUCE's documentation are silent:
//! - delay lengths scale with the sample rate, so the decay time does not depend on it; the
//!   damping coefficient does not scale;
//! - parameter changes ramp linearly over 10 ms;
//! - [`Reverb::process_mono`] is the left output of [`Reverb::process_stereo`] when both
//!   inputs carry the same signal and the width is 1.

use core::fmt;

use syrp_error::{Diagnostic, ErrorCode};
use syrp_rt::RtSafe;

use crate::control::SmoothedValue;

/// Freeverb's tunings: delays in samples at [`TUNING_RATE`], and the control scales.
const TUNING_RATE: f64 = 44_100.0;
const COMB_DELAYS: [u16; COMBS] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const ALLPASS_DELAYS: [u16; ALLPASSES] = [556, 441, 341, 225];
const RIGHT_SPREAD: u16 = 23;
const ALLPASS_GAIN: f32 = 0.5;
const INPUT_GAIN: f32 = 0.015;
const WET_SCALE: f32 = 3.0;
const DRY_SCALE: f32 = 2.0;
const DAMPING_SCALE: f32 = 0.4;
const ROOM_SCALE: f32 = 0.28;
const ROOM_OFFSET: f32 = 0.7;

const COMBS: usize = 8;
const ALLPASSES: usize = 4;
const RAMP_SECONDS: f64 = 0.01;
/// Frames processed per pass; bounds the scratch space on the stack.
const CHUNK: usize = 64;

/// Errors from sizing a [`Reverb`], catalogued in `errors/audio.toml`.
///
/// ```
/// use syrp_audio_basics::reverb::{Reverb, ReverbError};
/// use syrp_error::Diagnostic;
/// let err = Reverb::new(0.0).unwrap_err();
/// assert_eq!(err, ReverbError::InvalidSampleRate);
/// assert_eq!(err.code().as_str(), "SYRP-AUDIO-0003");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ReverbError {
    /// The sample rate is not finite and positive (`SYRP-AUDIO-0003`).
    InvalidSampleRate,
    /// The delay lines for this sample rate do not fit in memory (`SYRP-AUDIO-0015`).
    TooLarge,
}

impl fmt::Display for ReverbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidSampleRate => "sample rate must be finite and > 0",
            Self::TooLarge => "reverb delay lines for this sample rate do not fit in memory",
        })
    }
}

impl std::error::Error for ReverbError {}

impl Diagnostic for ReverbError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::InvalidSampleRate => "SYRP-AUDIO-0003",
            Self::TooLarge => "SYRP-AUDIO-0015",
        })
    }
}

/// The settings of a [`Reverb`]. Every value is clamped to `0.0..=1.0` (NaN becomes 0).
///
/// ```
/// use syrp_audio_basics::reverb::Parameters;
/// let p = Parameters::default().with_room_size(0.9).with_width(7.0);
/// assert_eq!((p.room_size(), p.width()), (0.9, 1.0));
/// assert_eq!((p.damping(), p.wet_level(), p.dry_level()), (0.5, 0.33, 0.4));
/// assert!(!p.is_frozen());
/// ```
#[doc(alias = "Reverb::Parameters")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Parameters {
    room_size: f32,
    damping: f32,
    wet_level: f32,
    dry_level: f32,
    width: f32,
    freeze_mode: f32,
}

impl Default for Parameters {
    fn default() -> Self {
        Self {
            room_size: 0.5,
            damping: 0.5,
            wet_level: 0.33,
            dry_level: 0.4,
            width: 1.0,
            freeze_mode: 0.0,
        }
    }
}

fn unit(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 1.0)
    }
}

impl Parameters {
    /// The room size; 1 is the largest room with the longest decay.
    ///
    /// ```
    /// assert_eq!(syrp_audio_basics::reverb::Parameters::default().room_size(), 0.5);
    /// ```
    #[must_use]
    pub fn room_size(&self) -> f32 {
        self.room_size
    }

    /// The damping of high frequencies; 0 is undamped and 1 fully damped.
    ///
    /// ```
    /// assert_eq!(syrp_audio_basics::reverb::Parameters::default().damping(), 0.5);
    /// ```
    #[must_use]
    pub fn damping(&self) -> f32 {
        self.damping
    }

    /// The level of the reverberated signal.
    ///
    /// ```
    /// assert_eq!(syrp_audio_basics::reverb::Parameters::default().wet_level(), 0.33);
    /// ```
    #[must_use]
    pub fn wet_level(&self) -> f32 {
        self.wet_level
    }

    /// The level of the unprocessed signal. Following Freeverb's scale, 0.5 is unity gain.
    ///
    /// ```
    /// assert_eq!(syrp_audio_basics::reverb::Parameters::default().dry_level(), 0.4);
    /// ```
    #[must_use]
    pub fn dry_level(&self) -> f32 {
        self.dry_level
    }

    /// The stereo width of the reverberated signal; 0 is mono and 1 widest.
    ///
    /// ```
    /// assert_eq!(syrp_audio_basics::reverb::Parameters::default().width(), 1.0);
    /// ```
    #[must_use]
    pub fn width(&self) -> f32 {
        self.width
    }

    /// The freeze control; see [`is_frozen`](Self::is_frozen).
    ///
    /// ```
    /// assert_eq!(syrp_audio_basics::reverb::Parameters::default().freeze_mode(), 0.0);
    /// ```
    #[must_use]
    pub fn freeze_mode(&self) -> f32 {
        self.freeze_mode
    }

    /// Whether [`freeze_mode`](Self::freeze_mode) is at least 0.5: the current tail then
    /// repeats without decaying and new input is left out of it.
    ///
    /// ```
    /// use syrp_audio_basics::reverb::Parameters;
    /// assert!(Parameters::default().with_freeze_mode(1.0).is_frozen());
    /// ```
    #[must_use]
    pub fn is_frozen(&self) -> bool {
        self.freeze_mode >= 0.5
    }

    /// Replaces [`room_size`](Self::room_size).
    ///
    /// ```
    /// use syrp_audio_basics::reverb::Parameters;
    /// assert_eq!(Parameters::default().with_room_size(-1.0).room_size(), 0.0);
    /// ```
    #[must_use]
    pub fn with_room_size(mut self, value: f32) -> Self {
        self.room_size = unit(value);
        self
    }

    /// Replaces [`damping`](Self::damping).
    ///
    /// ```
    /// use syrp_audio_basics::reverb::Parameters;
    /// assert_eq!(Parameters::default().with_damping(0.1).damping(), 0.1);
    /// ```
    #[must_use]
    pub fn with_damping(mut self, value: f32) -> Self {
        self.damping = unit(value);
        self
    }

    /// Replaces [`wet_level`](Self::wet_level).
    ///
    /// ```
    /// use syrp_audio_basics::reverb::Parameters;
    /// assert_eq!(Parameters::default().with_wet_level(0.2).wet_level(), 0.2);
    /// ```
    #[must_use]
    pub fn with_wet_level(mut self, value: f32) -> Self {
        self.wet_level = unit(value);
        self
    }

    /// Replaces [`dry_level`](Self::dry_level).
    ///
    /// ```
    /// use syrp_audio_basics::reverb::Parameters;
    /// assert_eq!(Parameters::default().with_dry_level(0.0).dry_level(), 0.0);
    /// ```
    #[must_use]
    pub fn with_dry_level(mut self, value: f32) -> Self {
        self.dry_level = unit(value);
        self
    }

    /// Replaces [`width`](Self::width).
    ///
    /// ```
    /// use syrp_audio_basics::reverb::Parameters;
    /// assert_eq!(Parameters::default().with_width(0.5).width(), 0.5);
    /// ```
    #[must_use]
    pub fn with_width(mut self, value: f32) -> Self {
        self.width = unit(value);
        self
    }

    /// Replaces [`freeze_mode`](Self::freeze_mode).
    ///
    /// ```
    /// use syrp_audio_basics::reverb::Parameters;
    /// assert_eq!(Parameters::default().with_freeze_mode(f32::NAN).freeze_mode(), 0.0);
    /// ```
    #[must_use]
    pub fn with_freeze_mode(mut self, value: f32) -> Self {
        self.freeze_mode = unit(value);
        self
    }
}

/// The smoothed gains that [`Parameters`] map to.
#[derive(Clone, Copy)]
struct Gains {
    input: SmoothedValue<f32>,
    feedback: SmoothedValue<f32>,
    damping: SmoothedValue<f32>,
    dry: SmoothedValue<f32>,
    wet_same: SmoothedValue<f32>,
    wet_cross: SmoothedValue<f32>,
}

impl Gains {
    /// Gains already at the values for `p`, ramping over [`RAMP_SECONDS`] from then on.
    fn new(p: &Parameters, sample_rate: f64) -> Self {
        let zero = SmoothedValue::new(0.0);
        let mut gains = Self {
            input: zero,
            feedback: zero,
            damping: zero,
            dry: zero,
            wet_same: zero,
            wet_cross: zero,
        };
        gains.aim(p);
        for gain in gains.all() {
            gain.reset(sample_rate, RAMP_SECONDS);
        }
        gains
    }

    fn all(&mut self) -> [&mut SmoothedValue<f32>; 6] {
        [
            &mut self.input,
            &mut self.feedback,
            &mut self.damping,
            &mut self.dry,
            &mut self.wet_same,
            &mut self.wet_cross,
        ]
    }

    fn aim(&mut self, p: &Parameters) {
        let (input, feedback, damping) = if p.is_frozen() {
            (0.0, 1.0, 0.0)
        } else {
            (
                INPUT_GAIN,
                p.room_size * ROOM_SCALE + ROOM_OFFSET,
                p.damping * DAMPING_SCALE,
            )
        };
        let wet = p.wet_level * WET_SCALE;
        self.input.set_target(input);
        self.feedback.set_target(feedback);
        self.damping.set_target(damping);
        self.dry.set_target(p.dry_level * DRY_SCALE);
        self.wet_same.set_target(wet * 0.5 * (1.0 + p.width));
        self.wet_cross.set_target(wet * 0.5 * (1.0 - p.width));
    }

    fn finish(&mut self) {
        for gain in self.all() {
            let target = gain.target();
            gain.set_current_and_target(target);
        }
    }
}

/// One circular delay line inside [`Reverb::delays`].
#[derive(Clone, Copy, Default)]
struct Line {
    start: usize,
    len: usize,
    pos: usize,
}

impl Line {
    /// Runs `step(delayed, i) -> new` for each of `n` samples through the line.
    #[inline(always)]
    fn run(&mut self, delays: &mut [f32], n: usize, mut step: impl FnMut(f32, usize) -> f32) {
        let ring = &mut delays[self.start..self.start + self.len];
        let mut done = 0;
        while done < n {
            let take = (n - done).min(self.len - self.pos);
            for (i, cell) in ring[self.pos..self.pos + take].iter_mut().enumerate() {
                *cell = step(*cell, done + i);
            }
            done += take;
            self.pos += take;
            if self.pos == self.len {
                self.pos = 0;
            }
        }
    }
}

/// One output side: its delay lines and the combs' low-pass states.
#[derive(Clone, Copy, Default)]
struct Side {
    combs: [Line; COMBS],
    low_pass: [f32; COMBS],
    allpasses: [Line; ALLPASSES],
}

impl Side {
    /// Fills `out` with the reverberation of `input`.
    fn render(
        &mut self,
        delays: &mut [f32],
        input: &[f32],
        feedback: &[f32; CHUNK],
        damping: &[f32; CHUNK],
        out: &mut [f32],
    ) {
        let n = input.len();
        out.fill(0.0);
        for (line, low_pass) in self.combs.iter_mut().zip(&mut self.low_pass) {
            let mut held = *low_pass;
            line.run(delays, n, |delayed, i| {
                // With no damping this is exactly `delayed`, so a frozen tail never drifts.
                held = delayed + (held - delayed) * damping[i];
                out[i] += delayed;
                input[i] + held * feedback[i]
            });
            *low_pass = held;
        }
        for line in &mut self.allpasses {
            line.run(delays, n, |delayed, i| {
                let x = out[i];
                out[i] = delayed - x;
                x + delayed * ALLPASS_GAIN
            });
        }
    }
}

/// A stereo reverb in the role of JUCE's `Reverb`; the [module docs](self) name its sources.
///
/// Processing, [`set_parameters`](Self::set_parameters) and [`reset`](Self::reset) are
/// RT-safe. [`new`](Self::new), [`set_sample_rate`](Self::set_sample_rate) and dropping a
/// reverb allocate or free the delay lines, so do them off the audio thread. Run it with
/// denormals flushed to zero, as Syrp hosts do for every process call, because its tail decays
/// towards silence. A NaN or infinite input stays in the tail until `reset`.
///
/// ```
/// use syrp_audio_basics::reverb::{Parameters, Reverb};
/// let mut reverb = Reverb::new(48_000.0)?;
/// reverb.set_parameters(Parameters::default().with_dry_level(0.0));
/// reverb.reset(); // jump to the new parameters
/// let (mut left, mut right) = ([0.0_f32; 2048], [0.0_f32; 2048]);
/// left[0] = 1.0;
/// reverb.process_stereo(&mut left, &mut right);
/// assert_eq!(left[0], 0.0);
/// assert!(right.iter().any(|&x| x != 0.0));
/// # Ok::<(), syrp_audio_basics::reverb::ReverbError>(())
/// ```
pub struct Reverb {
    parameters: Parameters,
    sample_rate: f64,
    gains: Gains,
    /// Every delay line, back to back: the left side, then the right.
    delays: Vec<f32>,
    sides: [Side; 2],
}

// SAFETY: the RT-safe methods (parameters, reset, processing) do bounded arithmetic on inline
// state and on `delays`, whose length never changes there: no allocation, lock, blocking or
// I/O. Moving a `Reverb` moves the `Vec` handle. The type docs say to construct, resize and
// drop it off the audio thread.
unsafe impl RtSafe for Reverb {}
// SAFETY: plain `Copy` data with no destructor; its methods are arithmetic.
unsafe impl RtSafe for Parameters {}

impl fmt::Debug for Reverb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reverb")
            .field("parameters", &self.parameters)
            .field("sample_rate", &self.sample_rate)
            .finish_non_exhaustive()
    }
}

/// Silent delay lines for `sample_rate`, and where each one lies.
fn lay_out(sample_rate: f64) -> Result<(Vec<f32>, [Side; 2]), ReverbError> {
    if !(sample_rate.is_finite() && sample_rate > 0.0) {
        return Err(ReverbError::InvalidSampleRate);
    }
    let mut total = 0_usize;
    let mut line = |delay: u16| {
        let len = (f64::from(delay) * (sample_rate / TUNING_RATE)).round();
        // `as` saturates, so an enormous rate fails the sum or the reservation below.
        let len = (len as usize).max(1);
        let start = total;
        total = total.checked_add(len).ok_or(ReverbError::TooLarge)?;
        Ok(Line { start, len, pos: 0 })
    };
    let mut sides = [Side::default(); 2];
    for (side, spread) in sides.iter_mut().zip([0, RIGHT_SPREAD]) {
        for (comb, delay) in side.combs.iter_mut().zip(COMB_DELAYS) {
            *comb = line(delay + spread)?;
        }
        for (allpass, delay) in side.allpasses.iter_mut().zip(ALLPASS_DELAYS) {
            *allpass = line(delay + spread)?;
        }
    }
    let mut delays = Vec::new();
    delays
        .try_reserve_exact(total)
        .map_err(|_| ReverbError::TooLarge)?;
    delays.resize(total, 0.0);
    Ok((delays, sides))
}

impl Reverb {
    /// A silent reverb with the default [`Parameters`] at `sample_rate` Hz. Allocates.
    ///
    /// # Errors
    /// [`ReverbError::InvalidSampleRate`] unless the rate is finite and positive, and
    /// [`ReverbError::TooLarge`] if its delay lines cannot be allocated.
    ///
    /// ```
    /// use syrp_audio_basics::reverb::{Parameters, Reverb};
    /// assert_eq!(Reverb::new(44_100.0)?.parameters(), Parameters::default());
    /// # Ok::<(), syrp_audio_basics::reverb::ReverbError>(())
    /// ```
    pub fn new(sample_rate: f64) -> Result<Self, ReverbError> {
        let (delays, sides) = lay_out(sample_rate)?;
        let parameters = Parameters::default();
        Ok(Self {
            parameters,
            sample_rate,
            gains: Gains::new(&parameters, sample_rate),
            delays,
            sides,
        })
    }

    /// The current parameters (the targets, while a change is being smoothed).
    ///
    /// ```
    /// use syrp_audio_basics::reverb::{Parameters, Reverb};
    /// let mut reverb = Reverb::new(44_100.0)?;
    /// let p = Parameters::default().with_damping(0.0);
    /// reverb.set_parameters(p);
    /// assert_eq!(reverb.parameters(), p);
    /// # Ok::<(), syrp_audio_basics::reverb::ReverbError>(())
    /// ```
    #[doc(alias = "getParameters")]
    #[must_use]
    pub fn parameters(&self) -> Parameters {
        self.parameters
    }

    /// Changes the parameters, gliding to them over the next 10 ms so the change does not
    /// click. Call [`reset`](Self::reset) to jump instead.
    ///
    /// ```
    /// use syrp_audio_basics::reverb::{Parameters, Reverb};
    /// let mut reverb = Reverb::new(44_100.0)?;
    /// reverb.set_parameters(Parameters::default().with_freeze_mode(1.0));
    /// # Ok::<(), syrp_audio_basics::reverb::ReverbError>(())
    /// ```
    #[doc(alias = "setParameters")]
    pub fn set_parameters(&mut self, parameters: Parameters) {
        self.parameters = parameters;
        self.gains.aim(&parameters);
    }

    /// The sample rate in Hz.
    ///
    /// ```
    /// use syrp_audio_basics::reverb::Reverb;
    /// assert_eq!(Reverb::new(96_000.0)?.sample_rate(), 96_000.0);
    /// # Ok::<(), syrp_audio_basics::reverb::ReverbError>(())
    /// ```
    #[must_use]
    pub fn sample_rate(&self) -> f64 {
        self.sample_rate
    }

    /// Prepares for a new sample rate: replaces the delay lines with silent ones and jumps to
    /// the current parameters. Allocates and frees. On an error nothing changes.
    ///
    /// # Errors
    /// See [`new`](Self::new).
    ///
    /// ```
    /// use syrp_audio_basics::reverb::Reverb;
    /// let mut reverb = Reverb::new(44_100.0)?;
    /// assert!(reverb.set_sample_rate(f64::NAN).is_err());
    /// reverb.set_sample_rate(48_000.0)?;
    /// assert_eq!(reverb.sample_rate(), 48_000.0);
    /// # Ok::<(), syrp_audio_basics::reverb::ReverbError>(())
    /// ```
    #[doc(alias = "setSampleRate")]
    pub fn set_sample_rate(&mut self, sample_rate: f64) -> Result<(), ReverbError> {
        (self.delays, self.sides) = lay_out(sample_rate)?;
        self.sample_rate = sample_rate;
        self.gains = Gains::new(&self.parameters, sample_rate);
        Ok(())
    }

    /// Silences the tail and jumps to the current parameters.
    ///
    /// ```
    /// use syrp_audio_basics::reverb::Reverb;
    /// let mut reverb = Reverb::new(8_000.0)?;
    /// reverb.process_mono(&mut [1.0; 400]);
    /// reverb.reset();
    /// let mut silence = [0.0; 400];
    /// reverb.process_mono(&mut silence);
    /// assert_eq!(silence, [0.0; 400]);
    /// # Ok::<(), syrp_audio_basics::reverb::ReverbError>(())
    /// ```
    pub fn reset(&mut self) {
        self.delays.fill(0.0);
        for side in &mut self.sides {
            side.low_pass = [0.0; COMBS];
        }
        self.gains.finish();
    }

    /// Applies the reverb to a stereo signal in place. If the slices differ in length, only
    /// the common length is processed.
    ///
    /// ```
    /// use syrp_audio_basics::reverb::Reverb;
    /// let mut reverb = Reverb::new(48_000.0)?;
    /// let (mut left, mut right) = ([0.5_f32; 256], [0.5_f32; 256]);
    /// reverb.process_stereo(&mut left, &mut right);
    /// # Ok::<(), syrp_audio_basics::reverb::ReverbError>(())
    /// ```
    #[doc(alias = "processStereo")]
    pub fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        let n = left.len().min(right.len());
        let blocks = left[..n]
            .chunks_mut(CHUNK)
            .zip(right[..n].chunks_mut(CHUNK));
        for (left, right) in blocks {
            let n = left.len();
            let mut input = [0.0; CHUNK];
            for ((x, l), r) in input.iter_mut().zip(&*left).zip(&*right) {
                *x = l + r;
            }
            let mut wet = [[0.0; CHUNK]; 2];
            self.render(&mut input[..n], &mut wet);
            for (i, (l, r)) in left.iter_mut().zip(right).enumerate() {
                let dry = self.gains.dry.next_value();
                let same = self.gains.wet_same.next_value();
                let cross = self.gains.wet_cross.next_value();
                let [a, b] = [wet[0][i], wet[1][i]];
                *l = *l * dry + a * same + b * cross;
                *r = *r * dry + b * same + a * cross;
            }
        }
    }

    /// Applies the reverb to a mono signal in place, ignoring the width. Only the left side's
    /// tail advances, so call [`reset`](Self::reset) before switching between mono and stereo.
    ///
    /// ```
    /// use syrp_audio_basics::reverb::Reverb;
    /// let mut reverb = Reverb::new(48_000.0)?;
    /// let mut samples = [0.5_f32; 256];
    /// reverb.process_mono(&mut samples);
    /// # Ok::<(), syrp_audio_basics::reverb::ReverbError>(())
    /// ```
    #[doc(alias = "processMono")]
    pub fn process_mono(&mut self, samples: &mut [f32]) {
        for block in samples.chunks_mut(CHUNK) {
            let n = block.len();
            let mut input = [0.0; CHUNK];
            for (x, s) in input.iter_mut().zip(&*block) {
                *x = s + s;
            }
            let mut wet = [[0.0; CHUNK]; 1];
            self.render(&mut input[..n], &mut wet);
            for (s, w) in block.iter_mut().zip(wet[0]) {
                let dry = self.gains.dry.next_value();
                // The two wet gains always add up to the full wet level.
                let level = self.gains.wet_same.next_value() + self.gains.wet_cross.next_value();
                *s = *s * dry + w * level;
            }
        }
    }

    /// Scales `input` (at most [`CHUNK`] samples) and renders the first `wet.len()` sides.
    fn render(&mut self, input: &mut [f32], wet: &mut [[f32; CHUNK]]) {
        let (mut feedback, mut damping) = ([0.0; CHUNK], [0.0; CHUNK]);
        for (i, x) in input.iter_mut().enumerate() {
            *x *= self.gains.input.next_value();
            feedback[i] = self.gains.feedback.next_value();
            damping[i] = self.gains.damping.next_value();
        }
        for (side, out) in self.sides.iter_mut().zip(wet) {
            let out = &mut out[..input.len()];
            side.render(&mut self.delays, input, &feedback, &damping, out);
        }
    }
}
