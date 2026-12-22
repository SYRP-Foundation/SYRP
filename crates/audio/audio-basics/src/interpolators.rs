// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Streaming resampling for scalar samples and SIMD packs of parallel channels.
//! Use one interpolator per independent stream. All operations are allocation-free.
//!
//! ```
//! use syrp_audio_basics::interpolators::{Interpolator, Linear};
//! let mut i = Interpolator::<Linear>::new();
//! let mut out = [0.0; 4];
//! assert_eq!(i.process(0.5, &[2.0, 4.0], &mut out), 2);
//! assert_eq!(out, [0.0, 1.0, 2.0, 3.0]);
//! ```

use crate::control::ControlSample;
use syrp_rt::RtSafe;

mod private {
    use super::ControlSample;

    pub trait Evaluate {
        const DELAY: usize;
        type History<S: ControlSample>: AsRef<[S]> + AsMut<[S]>;
        fn empty<S: ControlSample>() -> Self::History<S>;
        fn evaluate<S: ControlSample>(past: impl Fn(usize) -> S, t: f64) -> S;
    }
}

/// A sealed interpolation algorithm. All kernels use the same streaming interface.
///
/// ```
/// use syrp_audio_basics::interpolators::{Interpolator, Kernel, Linear};
/// fn delay<K: Kernel>() -> usize { Interpolator::<K>::new().base_latency() }
/// assert_eq!(delay::<Linear>(), 1);
/// ```
pub trait Kernel: private::Evaluate {}

/// Holds the newest sample. Zero samples of delay.
///
/// ```
/// use syrp_audio_basics::interpolators::{Interpolator, ZeroOrderHold};
/// assert_eq!(Interpolator::<ZeroOrderHold>::new().base_latency(), 0);
/// ```
pub struct ZeroOrderHold;
impl Kernel for ZeroOrderHold {}
impl private::Evaluate for ZeroOrderHold {
    const DELAY: usize = 0;
    type History<S: ControlSample> = [S; 1];
    fn empty<S: ControlSample>() -> [S; 1] {
        [S::zero(); 1]
    }
    fn evaluate<S: ControlSample>(past: impl Fn(usize) -> S, _: f64) -> S {
        past(0)
    }
}

/// Linear interpolation between two samples.
///
/// ```
/// use syrp_audio_basics::interpolators::{Interpolator, Linear};
/// assert_eq!(Interpolator::<Linear>::new().base_latency(), 1);
/// ```
pub struct Linear;
impl Kernel for Linear {}
impl private::Evaluate for Linear {
    const DELAY: usize = 1;
    type History<S: ControlSample> = [S; 2];
    fn empty<S: ControlSample>() -> [S; 2] {
        [S::zero(); 2]
    }
    fn evaluate<S: ControlSample>(past: impl Fn(usize) -> S, t: f64) -> S {
        past(1) + (past(0) - past(1)) * S::from_f64(t)
    }
}

/// Cubic Hermite interpolation with centred slopes at the two inner samples.
///
/// ```
/// use syrp_audio_basics::interpolators::{CatmullRom, Interpolator};
/// assert_eq!(Interpolator::<CatmullRom>::new().base_latency(), 2);
/// ```
pub struct CatmullRom;
impl Kernel for CatmullRom {}
impl private::Evaluate for CatmullRom {
    const DELAY: usize = 2;
    type History<S: ControlSample> = [S; 4];
    fn empty<S: ControlSample>() -> [S; 4] {
        [S::zero(); 4]
    }
    fn evaluate<S: ControlSample>(past: impl Fn(usize) -> S, t: f64) -> S {
        let (a, b, c, d) = (past(3), past(2), past(1), past(0));
        let u = 1.0 - t;
        b + (c - b) * S::from_f64(t * t * (1.0 + 2.0 * u))
            + ((c - a) * S::from_f64(u) - (d - b) * S::from_f64(t)) * S::from_f64(0.5 * t * u)
    }
}

/// Fourth-order Lagrange interpolation through five consecutive points.
///
/// ```
/// use syrp_audio_basics::interpolators::{Interpolator, Lagrange};
/// assert_eq!(Interpolator::<Lagrange>::new().base_latency(), 2);
/// ```
pub struct Lagrange;
impl Kernel for Lagrange {}
impl private::Evaluate for Lagrange {
    const DELAY: usize = 2;
    type History<S: ControlSample> = [S; 5];
    fn empty<S: ControlSample>() -> [S; 5] {
        [S::zero(); 5]
    }
    fn evaluate<S: ControlSample>(past: impl Fn(usize) -> S, t: f64) -> S {
        let mut sum = S::zero();
        for j in -2..=2 {
            let mut weight = 1.0;
            for k in -2..=2 {
                if k != j {
                    weight *= (t - f64::from(k)) / f64::from(j - k);
                }
            }
            sum += past((2 - j) as usize) * S::from_f64(weight);
        }
        sum
    }
}

/// A 200-tap Hann-windowed sinc with unity DC gain and 100 samples of delay.
/// Its bandwidth is fixed. Low-pass the input separately before downsampling.
///
/// ```
/// use syrp_audio_basics::interpolators::{Interpolator, WindowedSinc};
/// assert_eq!(Interpolator::<WindowedSinc>::new().base_latency(), 100);
/// ```
pub struct WindowedSinc;
impl Kernel for WindowedSinc {}
impl private::Evaluate for WindowedSinc {
    const DELAY: usize = 100;
    type History<S: ControlSample> = [S; 200];
    fn empty<S: ControlSample>() -> [S; 200] {
        [S::zero(); 200]
    }
    fn evaluate<S: ControlSample>(past: impl Fn(usize) -> S, t: f64) -> S {
        // sin(pi*(t+n)) alternates sign. Its common factor cancels on normalisation.
        let mut sum = S::zero();
        let mut norm = 0.0;
        // Scale before narrowing to keep the nearest weight bounded near integer phases.
        let scale = t.min(1.0 - t);
        // The window's cosine advances by a fixed angle per tap, so each value follows from the
        // two before it. Rounding stays below 1e-12 over 200 taps.
        let angle = core::f64::consts::PI / 100.0;
        let twice_cos = 2.0 * angle.cos();
        let mut cos = (angle * (t - 100.0)).cos();
        let mut cos_before = (angle * (t - 101.0)).cos();
        for age in 0..200 {
            let x = (age as f64 - 100.0) + t;
            let window = 0.5 + 0.5 * cos;
            (cos, cos_before) = (twice_cos * cos - cos_before, cos);
            let w = if age % 2 == 0 {
                window * (scale / x)
            } else {
                -window * (scale / x)
            };
            sum += past(age) * S::from_f64(w);
            norm += w;
        }
        sum * S::from_f64(1.0 / norm)
    }
}

/// A stateful resampler with inline history. `S` defaults to `f32` and may also be
/// `f64` or a floating-point SIMD pack. All lanes share the same fractional position.
///
/// ```
/// use syrp_audio_basics::interpolators::{Interpolator, Linear};
/// let mut i = Interpolator::<Linear, f64>::new();
/// let mut out = [0.0; 2];
/// i.process(1.0, &[3.0, 5.0], &mut out);
/// assert_eq!(out, [0.0, 3.0]);
/// ```
#[doc(alias = "GenericInterpolator")]
pub struct Interpolator<K: Kernel, S: ControlSample = f32> {
    history: K::History<S>,
    next: usize,
    phase: f64,
    correction: f64,
    ring_cursor: usize,
}

// SAFETY: both traits are sealed. History is a fixed array of numeric samples.
// Processing uses bounded arithmetic and slice reads without allocation, locks or I/O.
unsafe impl<K: Kernel, S: ControlSample> RtSafe for Interpolator<K, S> {}

impl<K: Kernel, S: ControlSample> Default for Interpolator<K, S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Kernel, S: ControlSample> Interpolator<K, S> {
    /// Starts with silent history and reads the first input on the first output.
    ///
    /// ```
    /// use syrp_audio_basics::interpolators::{Interpolator, Linear};
    /// let i = Interpolator::<Linear>::new();
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self {
            history: K::empty(),
            next: 0,
            phase: 1.0,
            correction: 0.0,
            ring_cursor: 0,
        }
    }

    /// Clears history, ring cursor and fractional position after a discontinuity.
    ///
    /// ```
    /// use syrp_audio_basics::interpolators::{Interpolator, Linear};
    /// let mut i = Interpolator::<Linear>::new();
    /// i.reset();
    /// ```
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Delay in input samples. Divide by the speed ratio for the delay in output samples.
    ///
    /// ```
    /// use syrp_audio_basics::interpolators::{Interpolator, Linear};
    /// assert_eq!(Interpolator::<Linear>::new().base_latency(), 1);
    /// ```
    #[must_use]
    #[doc(alias = "getBaseLatency")]
    pub fn base_latency(&self) -> usize {
        K::DELAY
    }

    /// Replaces output, advancing by `ratio` input samples per output sample.
    /// Pass the unconsumed suffix on the next call. Missing input is silence and
    /// does not count towards the returned number of samples read. All processing
    /// methods leave output and state unchanged for non-positive or non-finite ratios.
    ///
    /// ```
    /// use syrp_audio_basics::interpolators::{Interpolator, ZeroOrderHold};
    /// let mut i = Interpolator::<ZeroOrderHold>::new();
    /// let mut out = [0.0; 2];
    /// assert_eq!(i.process(0.5, &[3.0], &mut out), 1);
    /// assert_eq!(out, [3.0, 3.0]);
    /// ```
    pub fn process(&mut self, ratio: f64, input: &[S], output: &mut [S]) -> usize {
        self.run(ratio, input, output, false, None)
    }

    /// Like [`process`](Self::process), adding the result scaled by `gain`.
    ///
    /// ```
    /// use syrp_audio_basics::interpolators::{Interpolator, ZeroOrderHold};
    /// let mut out = [1.0];
    /// Interpolator::<ZeroOrderHold>::new().process_adding(1.0, &[4.0], &mut out, 0.5);
    /// assert_eq!(out, [3.0]);
    /// ```
    #[doc(alias = "processAdding")]
    pub fn process_adding(&mut self, ratio: f64, input: &[S], output: &mut [S], gain: S) -> usize {
        self.run(ratio, input, output, false, Some(gain))
    }

    /// Pass the full ring on every call. Both wrapping methods share a cursor
    /// that starts at zero and resumes modulo the ring length. Call [`reset`](Self::reset)
    /// before switching streams. Returns total reads including
    /// repeats (saturating at `usize::MAX`). Empty input supplies silence.
    ///
    /// ```
    /// use syrp_audio_basics::interpolators::{Interpolator, ZeroOrderHold};
    /// let mut out = [0.0; 3];
    /// Interpolator::<ZeroOrderHold>::new().process_wrapping(1.0, &[1.0,2.0], &mut out);
    /// assert_eq!(out, [1.0,2.0,1.0]);
    /// ```
    pub fn process_wrapping(&mut self, ratio: f64, input: &[S], output: &mut [S]) -> usize {
        self.run(ratio, input, output, true, None)
    }

    /// Like [`process_wrapping`](Self::process_wrapping), adding the result scaled by `gain`.
    ///
    /// ```
    /// use syrp_audio_basics::interpolators::{Interpolator, ZeroOrderHold};
    /// let mut out = [1.0; 2];
    /// Interpolator::<ZeroOrderHold>::new().process_adding_wrapping(1.0, &[2.0], &mut out, 0.5);
    /// assert_eq!(out, [2.0, 2.0]);
    /// ```
    pub fn process_adding_wrapping(
        &mut self,
        ratio: f64,
        input: &[S],
        output: &mut [S],
        gain: S,
    ) -> usize {
        self.run(ratio, input, output, true, Some(gain))
    }

    fn run(
        &mut self,
        ratio: f64,
        input: &[S],
        output: &mut [S],
        wrap: bool,
        gain: Option<S>,
    ) -> usize {
        if !ratio.is_finite() || ratio <= 0.0 {
            return 0;
        }
        let history = self.history.as_mut();
        let len = history.len();
        let mut used = 0usize;
        let circular = wrap && !input.is_empty();
        let mut cursor = if circular {
            self.ring_cursor % input.len()
        } else {
            0
        };
        for dst in output {
            let count = self.phase as usize;
            self.phase = self.phase.fract();
            // Only the most recent history can affect the result, even at very high ratios.
            let skip = count.saturating_sub(len);
            cursor = if circular {
                (cursor + skip % input.len()) % input.len()
            } else {
                cursor.saturating_add(skip).min(input.len())
            };
            for _ in skip..count {
                history[self.next] = input.get(cursor).copied().unwrap_or_default();
                self.next = (self.next + 1) % len;
                if cursor < input.len() {
                    cursor += 1;
                    if wrap && cursor == input.len() {
                        cursor = 0;
                    }
                }
            }
            used = if circular {
                used.saturating_add(count)
            } else {
                cursor
            };
            // `age < len`, so one step back around the ring is enough.
            let newest = self.next + len - 1;
            let past = |age: usize| {
                let i = newest - age;
                history[if i >= len { i - len } else { i }]
            };
            let value = if self.phase == 0.0 {
                past(K::DELAY)
            } else {
                K::evaluate(past, self.phase)
            };
            if let Some(g) = gain {
                *dst += value * g;
            } else {
                *dst = value;
            }
            // Carry addition roundoff across output samples and block boundaries.
            let step = ratio - self.correction;
            let next = self.phase + step;
            // A rounded ratio (e.g. 0.3) can still land just below an integer.
            // Snap only accumulated positions, never the supplied step itself.
            let boundary = next.round();
            if self.phase != 0.0 && boundary >= 1.0 && (next - boundary).abs() <= 4.0 * f64::EPSILON
            {
                self.phase = boundary;
                self.correction = 0.0;
            } else {
                self.correction = (next - self.phase) - step;
                self.phase = next;
            }
        }
        if circular {
            self.ring_cursor = cursor;
        }
        used
    }
}
