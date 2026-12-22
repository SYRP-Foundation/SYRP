// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ToneGeneratorAudioSource`].

use core::f64::consts::TAU;

use super::{AudioSource, AudioSourceChannelInfo};

/// The frequency of a new [`ToneGeneratorAudioSource`]: 440 Hz (Syrp's choice).
///
/// ```
/// assert_eq!(syrp_audio_basics::sources::DEFAULT_FREQUENCY, 440.0);
/// ```
pub const DEFAULT_FREQUENCY: f64 = 440.0;

/// The amplitude of a new [`ToneGeneratorAudioSource`]: 0.25, about -12 dB (Syrp's choice).
///
/// ```
/// assert_eq!(syrp_audio_basics::sources::DEFAULT_AMPLITUDE, 0.25);
/// ```
pub const DEFAULT_AMPLITUDE: f32 = 0.25;

/// Generates one sine wave on every channel.
///
/// Changes apply from the next block. A frequency change keeps the phase continuous; an
/// amplitude change is a step. The phase restarts at zero in
/// [`prepare_to_play`](AudioSource::prepare_to_play), and an unprepared generator is silent.
///
/// ```
/// use syrp_audio_basics::AudioBuffer;
/// use syrp_audio_basics::sources::{AudioSource, AudioSourceChannelInfo, ToneGeneratorAudioSource};
/// let mut tone = ToneGeneratorAudioSource::new();
/// tone.set_frequency(12_000.0);
/// tone.set_amplitude(0.5);
/// tone.prepare_to_play(4, 48_000.0);
/// let mut out = AudioBuffer::new(1, 4)?;
/// tone.get_next_audio_block(&mut AudioSourceChannelInfo::whole(out.as_block_mut()));
/// for (y, want) in out.channel(0).iter().zip([0.0, 0.5, 0.0, -0.5]) {
///     assert!((y - want).abs() < 1e-6);
/// }
/// # Ok::<(), syrp_audio_basics::BufferError>(())
/// ```
#[derive(Debug, Clone)]
pub struct ToneGeneratorAudioSource {
    amplitude: f32,
    frequency: f64,
    /// Zero while unprepared.
    seconds_per_frame: f64,
    /// In cycles, `0.0..1.0`.
    phase: f64,
}

impl Default for ToneGeneratorAudioSource {
    fn default() -> Self {
        Self::new()
    }
}

impl ToneGeneratorAudioSource {
    /// A generator with [`DEFAULT_FREQUENCY`] and [`DEFAULT_AMPLITUDE`].
    ///
    /// ```
    /// use syrp_audio_basics::sources::ToneGeneratorAudioSource;
    /// let tone = ToneGeneratorAudioSource::new();
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self {
            amplitude: DEFAULT_AMPLITUDE,
            frequency: DEFAULT_FREQUENCY,
            seconds_per_frame: 0.0,
            phase: 0.0,
        }
    }

    /// Sets the peak level, where `1.0` is full scale.
    ///
    /// ```
    /// use syrp_audio_basics::sources::ToneGeneratorAudioSource;
    /// ToneGeneratorAudioSource::new().set_amplitude(0.1);
    /// ```
    #[doc(alias = "setAmplitude")]
    pub fn set_amplitude(&mut self, amplitude: f32) {
        self.amplitude = amplitude;
    }

    /// Sets the frequency in Hz. A frequency that is not finite stops the phase from moving.
    ///
    /// ```
    /// use syrp_audio_basics::sources::ToneGeneratorAudioSource;
    /// ToneGeneratorAudioSource::new().set_frequency(1_000.0);
    /// ```
    #[doc(alias = "setFrequency")]
    pub fn set_frequency(&mut self, frequency: f64) {
        self.frequency = frequency;
    }
}

impl AudioSource for ToneGeneratorAudioSource {
    fn prepare_to_play(&mut self, _samples_per_block_expected: usize, sample_rate: f64) {
        self.seconds_per_frame = if sample_rate > 0.0 {
            sample_rate.recip()
        } else {
            0.0
        };
        self.phase = 0.0;
    }

    fn release_resources(&mut self) {
        self.seconds_per_frame = 0.0;
        self.phase = 0.0;
    }

    fn get_next_audio_block(&mut self, info: &mut AudioSourceChannelInfo<'_>) {
        let step = self.frequency * self.seconds_per_frame;
        let step = if step.is_finite() { step } else { 0.0 };
        let mut region = info.active_region();
        let mut channels = region.split_channels_mut();
        let mut phase = self.phase;
        let mut tick = || {
            let y = (phase * TAU).sin() as f32;
            phase = (phase + step).rem_euclid(1.0);
            y
        };
        if let Some(first) = channels.next() {
            for y in &mut *first {
                *y = tick() * self.amplitude;
            }
            for other in channels {
                other.copy_from_slice(first);
            }
        }
        // A block without channels still takes time.
        if info.channels() == 0 {
            (0..info.frames()).for_each(|_| _ = tick());
        }
        self.phase = phase;
    }
}
