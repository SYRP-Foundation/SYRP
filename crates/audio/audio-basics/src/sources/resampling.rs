// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ResamplingAudioSource`].
//!
//! Input frames pass through a linear-phase low-pass of [`TAPS`] taps, then through the
//! 200-tap [`WindowedSinc`] interpolator. At ratios up to 1 the low-pass is a plain delay of
//! the same length, so the timing never changes. Both delays are hidden by reading ahead.

use core::f64::consts::PI;

use super::{AudioSource, AudioSourceChannelInfo, MAX_CHANNELS, SourceError};
use crate::AudioBuffer;
use crate::interpolators::{Interpolator, WindowedSinc};

/// The largest ratio a [`ResamplingAudioSource`] accepts.
///
/// ```
/// assert_eq!(syrp_audio_basics::sources::MAX_RESAMPLING_RATIO, 256.0);
/// ```
pub const MAX_RESAMPLING_RATIO: f64 = 256.0;

/// How many frames a [`ResamplingAudioSource`] reads ahead of the frame it is playing, so that
/// its filters add no delay. It may hold up to two more.
///
/// ```
/// assert_eq!(syrp_audio_basics::sources::RESAMPLING_LOOK_AHEAD, 355);
/// ```
pub const RESAMPLING_LOOK_AHEAD: usize = HALF + 100;

/// The low-pass has `2 * HALF + 1` taps around its centre, and one zero tap to pad it to a
/// multiple of the SIMD width.
const HALF: usize = 255;
const TAPS: usize = 2 * HALF + 2;
/// Frames of input the low-pass needs besides the newest one.
const HISTORY: usize = TAPS - 1;
/// The most frames requested from the input, or rendered, at a time.
const CHUNK: usize = 1024;
/// Input frames over which the low-pass changes to a new cutoff.
const FADE: usize = 64;
/// The Kaiser window's shape for 100 dB of attenuation, and the width of the transition band it
/// then needs, in radians per frame (Kaiser's design formulas).
const KAISER_BETA: f64 = 0.1102 * (100.0 - 8.7);
const TRANSITION: f64 = (100.0 - 8.0) / (2.285 * (2 * HALF) as f64);
/// Above this ratio the pass band would vanish, so the cutoff stays where it is.
const LOWEST_CUTOFF_RATIO: f64 = 32.0;

/// Changes the sample rate, and so the speed and pitch, of its input source.
///
/// The ratio is the number of input frames per output frame: 2 plays twice as fast, 0.5 at
/// half speed, and exactly 1 passes the input through unchanged. The output is aligned with
/// the input at every ratio. For that, the source reads [`RESAMPLING_LOOK_AHEAD`] input frames
/// ahead, so moving or changing the input is heard that much later unless
/// [`flush_buffers`](Self::flush_buffers) is called.
///
/// # Quality
/// Measured with sines at ratios from 0.25 to 7.5 (`tests/resampling_source.rs`): up to 80% of
/// the lower of the two Nyquist frequencies, the gain stays within 0.01 dB and the error is
/// 100 dB below the signal. Nearer to the input's Nyquist frequency the error grows (83 dB
/// below at 90%). At ratios above 1, input that would alias is attenuated by 100 dB. The pass
/// band gets narrower at ratios above 8, and above 32 the low-pass no longer follows the ratio,
/// so some aliasing remains.
///
/// ```
/// use syrp_audio_basics::AudioBuffer;
/// use syrp_audio_basics::sources::{
///     AudioSource, AudioSourceChannelInfo, ResamplingAudioSource, ToneGeneratorAudioSource,
/// };
/// let mut source = ResamplingAudioSource::new(ToneGeneratorAudioSource::new(), 2)?;
/// source.set_resampling_ratio(44_100.0 / 48_000.0)?;
/// source.prepare_to_play(512, 48_000.0); // the input is prepared for 44.1 kHz
/// let mut out = AudioBuffer::new(2, 512)?;
/// source.get_next_audio_block(&mut AudioSourceChannelInfo::whole(out.as_block_mut()));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct ResamplingAudioSource<S = Box<dyn AudioSource>> {
    input: S,
    channels: usize,
    ratio: f64,
    /// The ratio of the last rendered frame, which the interpolators have yet to step by.
    last_ratio: f64,
    low_pass: LowPass,
    /// While prepared: per channel, [`HISTORY`] old frames and room for [`CHUNK`] new ones.
    raw: AudioBuffer<f32>,
    /// While prepared: room for [`CHUNK`] low-passed frames per channel.
    filtered: AudioBuffer<f32>,
    /// How many frames at the start of `filtered` the interpolators have not read.
    pending: usize,
    /// One per channel while prepared.
    interpolators: Vec<Voice>,
    /// Whether the look-ahead has been read since the last flush.
    primed: bool,
}

/// One channel's interpolator, wrapped for its `Debug`.
struct Voice(Interpolator<WindowedSinc>);

impl core::fmt::Debug for Voice {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Voice")
    }
}

impl<S: AudioSource> ResamplingAudioSource<S> {
    /// Resamples the first `channels` channels of `input`, at a ratio of 1. Channels of the
    /// output past those are silent. Allocates.
    ///
    /// # Errors
    /// [`SourceError::TooManyChannels`] above [`MAX_CHANNELS`].
    ///
    /// ```
    /// use syrp_audio_basics::sources::{ResamplingAudioSource, ToneGeneratorAudioSource};
    /// let source = ResamplingAudioSource::new(ToneGeneratorAudioSource::new(), 2)?;
    /// assert_eq!(source.resampling_ratio(), 1.0);
    /// # Ok::<(), syrp_audio_basics::sources::SourceError>(())
    /// ```
    pub fn new(input: S, channels: usize) -> Result<Self, SourceError> {
        if channels > MAX_CHANNELS {
            return Err(SourceError::TooManyChannels { channels });
        }
        Ok(Self {
            input,
            channels,
            ratio: 1.0,
            last_ratio: 1.0,
            low_pass: LowPass::new(),
            raw: AudioBuffer::default(),
            filtered: AudioBuffer::default(),
            pending: 0,
            interpolators: Vec::new(),
            primed: false,
        })
    }

    /// Sets how many input frames each output frame advances by, from the next block on. While
    /// playing, the output stays continuous: the read position does not jump, and the low-pass
    /// moves to its new cutoff over 64 input frames. RT-safe.
    ///
    /// # Errors
    /// [`SourceError::InvalidRatio`] unless the ratio is above 0 and at most
    /// [`MAX_RESAMPLING_RATIO`]; the ratio does not change then.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{ResamplingAudioSource, ToneGeneratorAudioSource};
    /// let mut source = ResamplingAudioSource::new(ToneGeneratorAudioSource::new(), 2)?;
    /// source.set_resampling_ratio(1.5)?;
    /// assert!(source.set_resampling_ratio(0.0).is_err());
    /// assert_eq!(source.resampling_ratio(), 1.5);
    /// # Ok::<(), syrp_audio_basics::sources::SourceError>(())
    /// ```
    #[doc(alias = "setResamplingRatio")]
    pub fn set_resampling_ratio(&mut self, ratio: f64) -> Result<(), SourceError> {
        // Written so that NaN fails too.
        if !(ratio > 0.0 && ratio <= MAX_RESAMPLING_RATIO) {
            return Err(SourceError::InvalidRatio { ratio });
        }
        self.ratio = ratio;
        self.low_pass.aim(ratio);
        if !self.primed {
            self.low_pass.finish();
        }
        Ok(())
    }

    /// The ratio set last.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{ResamplingAudioSource, ToneGeneratorAudioSource};
    /// let source = ResamplingAudioSource::new(ToneGeneratorAudioSource::new(), 1)?;
    /// assert_eq!(source.resampling_ratio(), 1.0);
    /// # Ok::<(), syrp_audio_basics::sources::SourceError>(())
    /// ```
    #[doc(alias = "getResamplingRatio")]
    #[must_use]
    pub fn resampling_ratio(&self) -> f64 {
        self.ratio
    }

    /// Forgets the frames read ahead and the filters' memory, as if playing starts anew. Call
    /// it after moving the input to another position. The next block reads the look-ahead
    /// again. RT-safe.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{ResamplingAudioSource, ToneGeneratorAudioSource};
    /// let mut source = ResamplingAudioSource::new(ToneGeneratorAudioSource::new(), 2)?;
    /// source.flush_buffers();
    /// # Ok::<(), syrp_audio_basics::sources::SourceError>(())
    /// ```
    #[doc(alias = "flushBuffers")]
    pub fn flush_buffers(&mut self) {
        self.raw.clear();
        self.interpolators.iter_mut().for_each(|v| v.0.reset());
        self.low_pass.finish();
        self.last_ratio = 1.0;
        self.pending = 0;
        self.primed = false;
    }

    /// The input source, for changing its settings.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{ResamplingAudioSource, ToneGeneratorAudioSource};
    /// let mut source = ResamplingAudioSource::new(ToneGeneratorAudioSource::new(), 2)?;
    /// source.input_mut().set_frequency(220.0);
    /// # Ok::<(), syrp_audio_basics::sources::SourceError>(())
    /// ```
    #[must_use]
    pub fn input_mut(&mut self) -> &mut S {
        &mut self.input
    }

    /// Reads and low-passes input until `frames` (at most [`CHUNK`]) frames are pending.
    fn fill(&mut self, frames: usize) {
        let n = frames.saturating_sub(self.pending);
        if n == 0 {
            return;
        }
        let new = HISTORY..HISTORY + n;
        for ch in 0..self.channels {
            self.raw.channel_mut(ch)[new.clone()].fill(0.0); // sources are handed silence
        }
        let mut info = AudioSourceChannelInfo::new(self.raw.as_block_mut(), HISTORY, n);
        self.input.get_next_audio_block(&mut info);
        for ch in 0..self.channels {
            let raw = self.raw.channel_mut(ch);
            let out = &mut self.filtered.channel_mut(ch)[self.pending..frames];
            self.low_pass.process(&raw[..HISTORY + n], out);
            raw.copy_within(n..HISTORY + n, 0);
        }
        self.low_pass.advance(n);
        self.pending = frames;
    }

    /// Renders `frames` frames at `ratio`, from `start` in `info` or into nowhere.
    fn render(
        &mut self,
        ratio: f64,
        mut info: Option<(&mut AudioSourceChannelInfo<'_>, usize)>,
        frames: usize,
    ) {
        let mut sink = [0.0; CHUNK];
        let mut used = 0;
        for (ch, voice) in self.interpolators.iter_mut().enumerate() {
            let out = match &mut info {
                Some((info, start)) if ch < info.channels() => {
                    &mut info.channel_mut(ch)[*start..*start + frames]
                }
                _ => &mut sink[..frames],
            };
            let filtered = self.filtered.channel_mut(ch);
            used = voice.0.process(ratio, &filtered[..self.pending], out);
            filtered.copy_within(used..self.pending, 0);
        }
        self.pending -= used;
        self.last_ratio = ratio;
    }
}

impl<S: AudioSource> AudioSource for ResamplingAudioSource<S> {
    /// Prepares the input for its own rate, `sample_rate` times the ratio, and flushes.
    fn prepare_to_play(&mut self, samples_per_block_expected: usize, sample_rate: f64) {
        let fits = "at most MAX_CHANNELS x (HISTORY + CHUNK) samples";
        self.raw = AudioBuffer::new(self.channels, HISTORY + CHUNK).expect(fits);
        self.filtered = AudioBuffer::new(self.channels, CHUNK).expect(fits);
        self.interpolators.clear();
        self.interpolators
            .resize_with(self.channels, || Voice(Interpolator::new()));
        self.flush_buffers();
        // A float-to-integer cast saturates.
        let block = (samples_per_block_expected as f64 * self.ratio).ceil() as usize;
        self.input
            .prepare_to_play(block.clamp(1, CHUNK), sample_rate * self.ratio);
    }

    fn release_resources(&mut self) {
        self.input.release_resources();
        self.raw = AudioBuffer::default();
        self.filtered = AudioBuffer::default();
        self.interpolators = Vec::new();
        self.flush_buffers();
    }

    fn get_next_audio_block(&mut self, info: &mut AudioSourceChannelInfo<'_>) {
        for ch in self.interpolators.len()..info.channels() {
            info.channel_mut(ch).fill(0.0);
        }
        if self.interpolators.is_empty() || info.frames() == 0 {
            return;
        }
        if !self.primed {
            self.fill(RESAMPLING_LOOK_AHEAD);
            self.render(1.0, None, RESAMPLING_LOOK_AHEAD);
            self.primed = true;
        }
        let mut done = 0;
        while done < info.frames() {
            // The first frame advances by less than `1 + last_ratio`, the others by `ratio`.
            let room = ((CHUNK - 3) as f64 - self.last_ratio) / self.ratio;
            let n = (info.frames() - done).min((room as usize).min(CHUNK - 1) + 1);
            let needed = (self.last_ratio + (n - 1) as f64 * self.ratio) as usize + 2;
            self.fill(needed);
            self.render(self.ratio, Some((info, done)), n);
            done += n;
        }
    }
}

/// The anti-aliasing filter, shared by all channels.
#[derive(Debug)]
struct LowPass {
    /// The right half of a Kaiser window, from its centre.
    window: Box<[f64]>,
    /// The cutoff ratio `to` was designed for; 1 is the plain delay.
    ratio: f64,
    from: Box<[f32; TAPS]>,
    to: Box<[f32; TAPS]>,
    /// Frames since the change from `from` to `to` began; [`FADE`] when it is over.
    faded: usize,
}

impl LowPass {
    fn new() -> Self {
        let scale = bessel_i0(KAISER_BETA);
        let window = (0..=HALF)
            .map(|n| {
                let x = n as f64 / HALF as f64;
                bessel_i0(KAISER_BETA * (1.0 - x * x).sqrt()) / scale
            })
            .collect();
        let mut this = Self {
            window,
            ratio: 1.0,
            from: Box::new([0.0; TAPS]),
            to: Box::new([0.0; TAPS]),
            faded: FADE,
        };
        this.design(1.0);
        this
    }

    /// Starts moving to the response for `ratio`, from wherever the last change has got to.
    fn aim(&mut self, ratio: f64) {
        let ratio = ratio.clamp(1.0, LOWEST_CUTOFF_RATIO);
        if ratio == self.ratio {
            return;
        }
        let mix = self.mix(0);
        for (from, to) in self.from.iter_mut().zip(&*self.to) {
            *from += (to - *from) * mix;
        }
        self.faded = 0;
        self.design(ratio);
    }

    fn finish(&mut self) {
        self.faded = FADE;
    }

    /// Sets `to`. The stop band starts at the output's Nyquist frequency.
    fn design(&mut self, ratio: f64) {
        self.ratio = ratio;
        // The filter reads oldest to newest, so its centre is HALF frames before the newest.
        let centre = TAPS - 1 - HALF;
        self.to.fill(0.0);
        if ratio <= 1.0 {
            self.to[centre] = 1.0;
            return;
        }
        let cutoff = PI / ratio - TRANSITION / 2.0;
        let tap = |n: usize| match n {
            0 => cutoff / PI,
            _ => self.window[n] * (cutoff * n as f64).sin() / (PI * n as f64),
        };
        let sum = tap(0) + 2.0 * (1..=HALF).map(tap).sum::<f64>();
        for n in 0..=HALF {
            let y = (tap(n) / sum) as f32;
            self.to[centre - n] = y;
            self.to[centre + n] = y;
        }
    }

    /// How far the change to `to` has got, `ahead` frames from now.
    fn mix(&self, ahead: usize) -> f32 {
        (self.faded + ahead).min(FADE) as f32 / FADE as f32
    }

    /// Filters one channel: `raw` holds [`HISTORY`] frames before the first of `out`.
    fn process(&self, raw: &[f32], out: &mut [f32]) {
        let delayed = self.ratio == 1.0;
        for (i, y) in out.iter_mut().enumerate() {
            let frames = &raw[i..i + TAPS];
            let to = if delayed {
                frames[TAPS - 1 - HALF]
            } else {
                dot(frames, &self.to)
            };
            let mix = self.mix(i);
            *y = if mix < 1.0 {
                let from = dot(frames, &self.from);
                from + (to - from) * mix
            } else {
                to
            };
        }
    }

    fn advance(&mut self, frames: usize) {
        self.faded = (self.faded + frames).min(FADE);
    }
}

fn dot(a: &[f32], b: &[f32; TAPS]) -> f32 {
    const LANES: usize = 16;
    let mut sums = [0.0; LANES];
    for (a, b) in a.chunks_exact(LANES).zip(b.chunks_exact(LANES)) {
        for ((sum, a), b) in sums.iter_mut().zip(a).zip(b) {
            *sum += a * b;
        }
    }
    sums.iter().sum()
}

/// The modified Bessel function of the first kind and order zero, by its power series.
fn bessel_i0(x: f64) -> f64 {
    let quarter = x * x / 4.0;
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > sum * 1e-17 {
        term *= quarter / (k * k);
        sum += term;
        k += 1.0;
    }
    sum
}
