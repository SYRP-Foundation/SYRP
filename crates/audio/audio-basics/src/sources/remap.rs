// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ChannelRemappingAudioSource`].

use super::{AudioSource, AudioSourceChannelInfo, MAX_CHANNELS, MAX_CHUNK, SourceError};
use crate::AudioBuffer;

/// Connections from an input-source channel to a channel of the outer block, one per
/// input-source channel.
#[derive(Debug, Default)]
struct Map(Vec<(usize, usize)>);

impl Map {
    fn connect(&mut self, inner: usize, outer: usize) {
        match self.0.iter_mut().find(|link| link.0 == inner) {
            Some(link) => link.1 = outer,
            None => self.0.push((inner, outer)),
        }
    }

    fn get(&self, inner: usize) -> Option<usize> {
        self.0
            .iter()
            .find(|link| link.0 == inner)
            .map(|link| link.1)
    }
}

/// Gives its input source a different number or order of channels.
///
/// The input source plays into a private block of
/// [`number_of_channels_to_produce`](Self::number_of_channels_to_produce) channels, 2 unless
/// changed. *Input* mappings copy channels of the incoming block into the private block first;
/// *output* mappings then copy channels of the private block to the outgoing one. A new source
/// has no mappings, so it is silent: unmapped channels of the private block are fed silence,
/// and channels of the outgoing block that nothing maps to are silent.
///
/// Mappings to channels that a block does not have are kept but do nothing. If several output
/// mappings share a destination, they are added together.
///
/// ```
/// use syrp_audio_basics::AudioBuffer;
/// use syrp_audio_basics::sources::{
///     AudioSource, AudioSourceChannelInfo, ChannelRemappingAudioSource, MemoryAudioSource,
/// };
/// let mut clip = AudioBuffer::new(2, 1)?;
/// clip.channel_mut(0)[0] = 0.25;
/// clip.channel_mut(1)[0] = 0.75;
/// let mut swap = ChannelRemappingAudioSource::new(MemoryAudioSource::new(clip, true));
/// swap.set_output_channel_mapping(0, 1);
/// swap.set_output_channel_mapping(1, 0);
/// swap.prepare_to_play(1, 48_000.0);
/// let mut out = AudioBuffer::new(2, 1)?;
/// swap.get_next_audio_block(&mut AudioSourceChannelInfo::whole(out.as_block_mut()));
/// assert_eq!((out.channel(0)[0], out.channel(1)[0]), (0.75, 0.25));
/// # Ok::<(), syrp_audio_basics::BufferError>(())
/// ```
#[derive(Debug)]
pub struct ChannelRemappingAudioSource<S = Box<dyn AudioSource>> {
    input: S,
    channels: usize,
    input_map: Map,
    output_map: Map,
    /// `channels` channels while prepared, with no frames otherwise.
    scratch: AudioBuffer<f32>,
}

impl<S: AudioSource> ChannelRemappingAudioSource<S> {
    /// Remaps `input`, starting without mappings.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{ChannelRemappingAudioSource, ToneGeneratorAudioSource};
    /// let source = ChannelRemappingAudioSource::new(ToneGeneratorAudioSource::new());
    /// assert_eq!(source.remapped_output_channel(0), None);
    /// ```
    #[must_use]
    pub fn new(input: S) -> Self {
        Self {
            input,
            channels: 2,
            input_map: Map::default(),
            output_map: Map::default(),
            scratch: AudioBuffer::default(),
        }
    }

    /// Sets how many channels the input source is asked for. Allocates while prepared, so call
    /// it off the audio thread.
    ///
    /// # Errors
    /// [`SourceError::TooManyChannels`] above [`MAX_CHANNELS`]; nothing changes then.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{ChannelRemappingAudioSource, ToneGeneratorAudioSource};
    /// let mut source = ChannelRemappingAudioSource::new(ToneGeneratorAudioSource::new());
    /// source.set_number_of_channels_to_produce(6)?;
    /// assert_eq!(source.number_of_channels_to_produce(), 6);
    /// # Ok::<(), syrp_audio_basics::sources::SourceError>(())
    /// ```
    #[doc(alias = "setNumberOfChannelsToProduce")]
    pub fn set_number_of_channels_to_produce(
        &mut self,
        channels: usize,
    ) -> Result<(), SourceError> {
        if channels > MAX_CHANNELS {
            return Err(SourceError::TooManyChannels { channels });
        }
        self.channels = channels;
        self.resize(self.scratch.frames());
        Ok(())
    }

    /// How many channels the input source is asked for.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{ChannelRemappingAudioSource, ToneGeneratorAudioSource};
    /// let source = ChannelRemappingAudioSource::new(ToneGeneratorAudioSource::new());
    /// assert_eq!(source.number_of_channels_to_produce(), 2);
    /// ```
    #[must_use]
    pub fn number_of_channels_to_produce(&self) -> usize {
        self.channels
    }

    /// Removes every mapping, which leaves the source silent.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{ChannelRemappingAudioSource, ToneGeneratorAudioSource};
    /// let mut source = ChannelRemappingAudioSource::new(ToneGeneratorAudioSource::new());
    /// source.set_output_channel_mapping(0, 1);
    /// source.clear_all_mappings();
    /// assert_eq!(source.remapped_output_channel(0), None);
    /// ```
    #[doc(alias = "clearAllMappings")]
    pub fn clear_all_mappings(&mut self) {
        self.input_map.0.clear();
        self.output_map.0.clear();
    }

    /// Feeds channel `source_channel` of the incoming block to channel `dest_channel` of the
    /// input source, replacing any earlier mapping of `dest_channel`. May allocate.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{ChannelRemappingAudioSource, ToneGeneratorAudioSource};
    /// let mut source = ChannelRemappingAudioSource::new(ToneGeneratorAudioSource::new());
    /// source.set_input_channel_mapping(0, 3);
    /// assert_eq!(source.remapped_input_channel(0), Some(3));
    /// ```
    #[doc(alias = "setInputChannelMapping")]
    pub fn set_input_channel_mapping(&mut self, dest_channel: usize, source_channel: usize) {
        self.input_map.connect(dest_channel, source_channel);
    }

    /// Sends channel `source_channel` of the input source to channel `dest_channel` of the
    /// outgoing block, replacing any earlier mapping of `source_channel`. May allocate.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{ChannelRemappingAudioSource, ToneGeneratorAudioSource};
    /// let mut source = ChannelRemappingAudioSource::new(ToneGeneratorAudioSource::new());
    /// source.set_output_channel_mapping(1, 0);
    /// assert_eq!(source.remapped_output_channel(1), Some(0));
    /// ```
    #[doc(alias = "setOutputChannelMapping")]
    pub fn set_output_channel_mapping(&mut self, source_channel: usize, dest_channel: usize) {
        self.output_map.connect(source_channel, dest_channel);
    }

    /// The incoming channel that feeds channel `input_channel` of the input source.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{ChannelRemappingAudioSource, ToneGeneratorAudioSource};
    /// let source = ChannelRemappingAudioSource::new(ToneGeneratorAudioSource::new());
    /// assert_eq!(source.remapped_input_channel(0), None);
    /// ```
    #[doc(alias = "getRemappedInputChannel")]
    #[must_use]
    pub fn remapped_input_channel(&self, input_channel: usize) -> Option<usize> {
        self.input_map.get(input_channel)
    }

    /// The outgoing channel that channel `output_channel` of the input source is sent to.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{ChannelRemappingAudioSource, ToneGeneratorAudioSource};
    /// let mut source = ChannelRemappingAudioSource::new(ToneGeneratorAudioSource::new());
    /// source.set_output_channel_mapping(0, 5);
    /// assert_eq!(source.remapped_output_channel(0), Some(5));
    /// ```
    #[doc(alias = "getRemappedOutputChannel")]
    #[must_use]
    pub fn remapped_output_channel(&self, output_channel: usize) -> Option<usize> {
        self.output_map.get(output_channel)
    }

    /// The input source, for changing its settings.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{ChannelRemappingAudioSource, ToneGeneratorAudioSource};
    /// let mut source = ChannelRemappingAudioSource::new(ToneGeneratorAudioSource::new());
    /// source.input_mut().set_frequency(220.0);
    /// ```
    #[must_use]
    pub fn input_mut(&mut self) -> &mut S {
        &mut self.input
    }

    fn resize(&mut self, frames: usize) {
        self.scratch = AudioBuffer::new(self.channels, frames)
            .expect("at most MAX_CHANNELS x MAX_CHUNK samples");
    }
}

impl<S: AudioSource> AudioSource for ChannelRemappingAudioSource<S> {
    fn prepare_to_play(&mut self, samples_per_block_expected: usize, sample_rate: f64) {
        self.resize(samples_per_block_expected.clamp(1, MAX_CHUNK));
        self.input
            .prepare_to_play(samples_per_block_expected, sample_rate);
    }

    fn release_resources(&mut self) {
        self.scratch = AudioBuffer::default();
        self.input.release_resources();
    }

    fn get_next_audio_block(&mut self, info: &mut AudioSourceChannelInfo<'_>) {
        let chunk = self.scratch.frames();
        if chunk == 0 {
            info.clear_active_region();
            return;
        }
        let mut done = 0;
        while done < info.frames() {
            let n = chunk.min(info.frames() - done);
            let mut part = info.slice(done..done + n);
            self.scratch.clear();
            for &(inner, outer) in &self.input_map.0 {
                if inner < self.channels && outer < part.channels() {
                    self.scratch.channel_mut(inner)[..n].copy_from_slice(part.channel(outer));
                }
            }
            self.input
                .get_next_audio_block(&mut AudioSourceChannelInfo::new(
                    self.scratch.as_block_mut(),
                    0,
                    n,
                ));
            part.clear_active_region();
            for &(inner, outer) in &self.output_map.0 {
                if inner < self.channels && outer < part.channels() {
                    let from = &self.scratch.channel(inner)[..n];
                    for (y, x) in part.channel_mut(outer).iter_mut().zip(from) {
                        *y += x;
                    }
                }
            }
            done += n;
        }
    }
}
