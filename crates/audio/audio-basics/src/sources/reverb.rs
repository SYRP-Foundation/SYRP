// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ReverbAudioSource`].

use super::{AudioSource, AudioSourceChannelInfo};
use crate::reverb::{Parameters, Reverb, ReverbError};

/// Applies a [`Reverb`] to its input source.
///
/// One channel gets the mono reverb; with more, the first two get the stereo reverb and the
/// rest pass through. The input also passes through unchanged while the source is bypassed or
/// unprepared. The delay lines exist only between
/// [`prepare_to_play`](AudioSource::prepare_to_play) and
/// [`release_resources`](AudioSource::release_resources).
///
/// ```
/// use syrp_audio_basics::AudioBuffer;
/// use syrp_audio_basics::reverb::Parameters;
/// use syrp_audio_basics::sources::{
///     AudioSource, AudioSourceChannelInfo, ReverbAudioSource, ToneGeneratorAudioSource,
/// };
/// let mut source = ReverbAudioSource::new(ToneGeneratorAudioSource::new());
/// source.set_parameters(Parameters::default().with_room_size(0.9));
/// source.prepare_to_play(512, 48_000.0);
/// let mut out = AudioBuffer::new(2, 512)?;
/// source.get_next_audio_block(&mut AudioSourceChannelInfo::whole(out.as_block_mut()));
/// # Ok::<(), syrp_audio_basics::BufferError>(())
/// ```
#[derive(Debug)]
pub struct ReverbAudioSource<S = Box<dyn AudioSource>> {
    input: S,
    parameters: Parameters,
    bypassed: bool,
    /// `None` while unprepared.
    reverb: Option<Reverb>,
    error: Option<ReverbError>,
}

impl<S: AudioSource> ReverbAudioSource<S> {
    /// Adds a reverb with the default [`Parameters`] to `input`.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{ReverbAudioSource, ToneGeneratorAudioSource};
    /// assert!(!ReverbAudioSource::new(ToneGeneratorAudioSource::new()).is_bypassed());
    /// ```
    #[must_use]
    pub fn new(input: S) -> Self {
        Self {
            input,
            parameters: Parameters::default(),
            bypassed: false,
            reverb: None,
            error: None,
        }
    }

    /// The reverb's parameters.
    ///
    /// ```
    /// use syrp_audio_basics::reverb::Parameters;
    /// use syrp_audio_basics::sources::{ReverbAudioSource, ToneGeneratorAudioSource};
    /// let source = ReverbAudioSource::new(ToneGeneratorAudioSource::new());
    /// assert_eq!(source.parameters(), Parameters::default());
    /// ```
    #[doc(alias = "getParameters")]
    #[must_use]
    pub fn parameters(&self) -> Parameters {
        self.parameters
    }

    /// Changes the reverb's parameters. While playing, the reverb glides to them as
    /// [`Reverb::set_parameters`] describes. RT-safe.
    ///
    /// ```
    /// use syrp_audio_basics::reverb::Parameters;
    /// use syrp_audio_basics::sources::{ReverbAudioSource, ToneGeneratorAudioSource};
    /// let mut source = ReverbAudioSource::new(ToneGeneratorAudioSource::new());
    /// source.set_parameters(Parameters::default().with_damping(0.1));
    /// assert_eq!(source.parameters().damping(), 0.1);
    /// ```
    #[doc(alias = "setParameters")]
    pub fn set_parameters(&mut self, parameters: Parameters) {
        self.parameters = parameters;
        if let Some(reverb) = &mut self.reverb {
            reverb.set_parameters(parameters);
        }
    }

    /// Turns the reverb off (`true`) or on. A change also silences the tail, so an old tail
    /// does not come back when the reverb is switched on again (Syrp's choice). RT-safe.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{ReverbAudioSource, ToneGeneratorAudioSource};
    /// let mut source = ReverbAudioSource::new(ToneGeneratorAudioSource::new());
    /// source.set_bypassed(true);
    /// assert!(source.is_bypassed());
    /// ```
    #[doc(alias = "setBypassed")]
    pub fn set_bypassed(&mut self, bypassed: bool) {
        if self.bypassed != bypassed {
            self.bypassed = bypassed;
            if let Some(reverb) = &mut self.reverb {
                reverb.reset();
            }
        }
    }

    /// Whether the reverb is turned off.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{ReverbAudioSource, ToneGeneratorAudioSource};
    /// assert!(!ReverbAudioSource::new(ToneGeneratorAudioSource::new()).is_bypassed());
    /// ```
    #[doc(alias = "isBypassed")]
    #[must_use]
    pub fn is_bypassed(&self) -> bool {
        self.bypassed
    }

    /// Why the last [`prepare_to_play`](AudioSource::prepare_to_play) could not set up the
    /// reverb (an invalid sample rate, or delay lines that do not fit in memory). The input
    /// passes through unchanged after such an error.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{AudioSource, ReverbAudioSource, ToneGeneratorAudioSource};
    /// let mut source = ReverbAudioSource::new(ToneGeneratorAudioSource::new());
    /// source.prepare_to_play(512, 0.0);
    /// assert!(source.prepare_error().is_some());
    /// source.prepare_to_play(512, 48_000.0);
    /// assert!(source.prepare_error().is_none());
    /// ```
    #[must_use]
    pub fn prepare_error(&self) -> Option<ReverbError> {
        self.error
    }

    /// The input source, for changing its settings.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{ReverbAudioSource, ToneGeneratorAudioSource};
    /// let mut source = ReverbAudioSource::new(ToneGeneratorAudioSource::new());
    /// source.input_mut().set_frequency(220.0);
    /// ```
    #[must_use]
    pub fn input_mut(&mut self) -> &mut S {
        &mut self.input
    }
}

impl<S: AudioSource> AudioSource for ReverbAudioSource<S> {
    fn prepare_to_play(&mut self, samples_per_block_expected: usize, sample_rate: f64) {
        self.input
            .prepare_to_play(samples_per_block_expected, sample_rate);
        self.reverb = None;
        match Reverb::new(sample_rate) {
            Ok(mut reverb) => {
                reverb.set_parameters(self.parameters);
                reverb.reset();
                self.reverb = Some(reverb);
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn release_resources(&mut self) {
        self.input.release_resources();
        self.reverb = None;
    }

    fn get_next_audio_block(&mut self, info: &mut AudioSourceChannelInfo<'_>) {
        self.input.get_next_audio_block(info);
        let Some(reverb) = self.reverb.as_mut().filter(|_| !self.bypassed) else {
            return;
        };
        let mut region = info.active_region();
        let mut channels = region.split_channels_mut();
        match (channels.next(), channels.next()) {
            (Some(left), Some(right)) => reverb.process_stereo(left, right),
            (Some(mono), None) => reverb.process_mono(mono),
            _ => {}
        }
    }
}
