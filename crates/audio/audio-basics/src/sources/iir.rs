// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`IirFilterAudioSource`].

use super::{AudioSource, AudioSourceChannelInfo, MAX_CHANNELS};
use crate::iir::{IirCoefficients, IirFilter};

/// Runs one [`IirFilter`] per channel over its input source.
///
/// It starts inactive, passing the input through. Channels from [`MAX_CHANNELS`] up are never
/// filtered. Preparing clears the filters' memory but keeps their coefficients.
///
/// ```
/// use syrp_audio_basics::AudioBuffer;
/// use syrp_audio_basics::iir::IirCoefficients;
/// use syrp_audio_basics::sources::{
///     AudioSource, AudioSourceChannelInfo, IirFilterAudioSource, ToneGeneratorAudioSource,
/// };
/// let mut source = IirFilterAudioSource::new(ToneGeneratorAudioSource::new());
/// source.set_coefficients(IirCoefficients::make_low_pass(48_000.0, 200.0)?);
/// source.prepare_to_play(512, 48_000.0);
/// let mut out = AudioBuffer::new(2, 512)?;
/// source.get_next_audio_block(&mut AudioSourceChannelInfo::whole(out.as_block_mut()));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[doc(alias = "IIRFilterAudioSource")]
#[derive(Debug)]
pub struct IirFilterAudioSource<S = Box<dyn AudioSource>> {
    input: S,
    filters: Box<[IirFilter<f32>]>,
}

impl<S: AudioSource> IirFilterAudioSource<S> {
    /// Filters `input`, inactive until coefficients are set. Allocates.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{IirFilterAudioSource, ToneGeneratorAudioSource};
    /// let source = IirFilterAudioSource::new(ToneGeneratorAudioSource::new());
    /// ```
    #[must_use]
    pub fn new(input: S) -> Self {
        Self {
            input,
            filters: vec![IirFilter::new(); MAX_CHANNELS].into_boxed_slice(),
        }
    }

    /// Applies `coefficients` to every channel from the next block, keeping the filters'
    /// memory. RT-safe.
    ///
    /// ```
    /// use syrp_audio_basics::iir::IirCoefficients;
    /// use syrp_audio_basics::sources::{IirFilterAudioSource, ToneGeneratorAudioSource};
    /// let mut source = IirFilterAudioSource::new(ToneGeneratorAudioSource::new());
    /// source.set_coefficients(IirCoefficients::make_high_pass(48_000.0, 80.0)?);
    /// # Ok::<(), syrp_audio_basics::iir::IirError>(())
    /// ```
    #[doc(alias = "setCoefficients")]
    pub fn set_coefficients(&mut self, coefficients: IirCoefficients) {
        for filter in &mut self.filters {
            filter.set_coefficients(coefficients);
        }
    }

    /// Makes every filter pass its input through unchanged. RT-safe.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{IirFilterAudioSource, ToneGeneratorAudioSource};
    /// IirFilterAudioSource::new(ToneGeneratorAudioSource::new()).make_inactive();
    /// ```
    #[doc(alias = "makeInactive")]
    pub fn make_inactive(&mut self) {
        self.filters.iter_mut().for_each(IirFilter::make_inactive);
    }

    /// The input source, for changing its settings.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{IirFilterAudioSource, ToneGeneratorAudioSource};
    /// let mut source = IirFilterAudioSource::new(ToneGeneratorAudioSource::new());
    /// source.input_mut().set_frequency(220.0);
    /// ```
    #[must_use]
    pub fn input_mut(&mut self) -> &mut S {
        &mut self.input
    }
}

impl<S: AudioSource> AudioSource for IirFilterAudioSource<S> {
    fn prepare_to_play(&mut self, samples_per_block_expected: usize, sample_rate: f64) {
        self.input
            .prepare_to_play(samples_per_block_expected, sample_rate);
        self.filters.iter_mut().for_each(IirFilter::reset);
    }

    fn release_resources(&mut self) {
        self.input.release_resources();
    }

    fn get_next_audio_block(&mut self, info: &mut AudioSourceChannelInfo<'_>) {
        self.input.get_next_audio_block(info);
        let mut region = info.active_region();
        for (channel, filter) in region.split_channels_mut().zip(&mut self.filters) {
            filter.process_samples(channel);
        }
    }
}
