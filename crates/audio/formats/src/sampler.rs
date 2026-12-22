// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The sampler: [`NoteSet`], [`SamplerSound`], [`Sampler`] and [`SamplerVoice`].

use std::fmt;
use std::marker::PhantomData;
use std::ops::RangeInclusive;
use std::sync::Arc;

use syrp_audio_basics::AudioBuffer;
use syrp_audio_basics::control::{Adsr, AdsrParams};
use syrp_audio_basics::voice::{NoteStart, Voice, VoicePool, VoicePoolError, VoiceSample};
use syrp_format_api::AudioReader;

use crate::FormatsError;

/// A set of MIDI notes (0 to 127). Higher numbers are never in a set.
///
/// ```
/// use syrp_formats::NoteSet;
/// let mut keys = NoteSet::range(60..=72);
/// keys.insert(36);
/// assert!(keys.contains(36) && keys.contains(72) && !keys.contains(73));
/// assert_eq!(keys.len(), 14);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct NoteSet(u128);

impl NoteSet {
    /// No notes.
    ///
    /// ```
    /// assert!(syrp_formats::NoteSet::empty().is_empty());
    /// ```
    #[must_use]
    pub const fn empty() -> Self {
        Self(0)
    }

    /// All 128 notes.
    ///
    /// ```
    /// assert_eq!(syrp_formats::NoteSet::all().len(), 128);
    /// ```
    #[must_use]
    pub const fn all() -> Self {
        Self(u128::MAX)
    }

    /// The notes in `notes`.
    ///
    /// ```
    /// assert_eq!(syrp_formats::NoteSet::range(100..=255).len(), 28);
    /// ```
    #[must_use]
    pub fn range(notes: RangeInclusive<u8>) -> Self {
        notes.collect()
    }

    /// Adds `note`. Numbers above 127 are ignored.
    ///
    /// ```
    /// let mut keys = syrp_formats::NoteSet::empty();
    /// keys.insert(60);
    /// assert!(keys.contains(60));
    /// ```
    pub fn insert(&mut self, note: u8) {
        self.0 |= 1_u128.checked_shl(note.into()).unwrap_or(0);
    }

    /// Whether `note` is in the set.
    ///
    /// ```
    /// assert!(!syrp_formats::NoteSet::all().contains(128));
    /// ```
    #[must_use]
    pub fn contains(self, note: u8) -> bool {
        self.0.checked_shr(note.into()).unwrap_or(0) & 1 == 1
    }

    /// How many notes are in the set.
    ///
    /// ```
    /// assert_eq!(syrp_formats::NoteSet::range(60..=60).len(), 1);
    /// ```
    #[must_use]
    pub fn len(self) -> usize {
        self.0.count_ones() as usize
    }

    /// Whether the set has no notes.
    ///
    /// ```
    /// assert!(!syrp_formats::NoteSet::all().is_empty());
    /// ```
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl FromIterator<u8> for NoteSet {
    fn from_iter<I: IntoIterator<Item = u8>>(notes: I) -> Self {
        let mut set = Self::empty();
        notes.into_iter().for_each(|n| set.insert(n));
        set
    }
}

/// A recording held in memory, the notes it plays on and its fades.
///
/// Its audio is what the reader gives, in one or two channels: of a file with more, the first
/// two (Syrp's choice).
///
/// ```
/// use syrp_format_api::AudioReader;
/// use syrp_formats::{FormatsError, NoteSet, SamplerSound};
/// /// A piano note recorded at middle C, for the octave around it.
/// fn piano(file: &mut dyn AudioReader) -> Result<SamplerSound, FormatsError> {
///     SamplerSound::new("piano C4", file, NoteSet::range(54..=66), 60, 0.0, 0.2, 10.0)
/// }
/// ```
pub struct SamplerSound {
    name: String,
    /// `frames` frames and one of silence, which the last one is interpolated towards.
    audio: AudioBuffer<f32>,
    frames: usize,
    sample_rate: f64,
    notes: NoteSet,
    root_note: u8,
    envelope: AdsrParams<f32>,
}

impl fmt::Debug for SamplerSound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SamplerSound")
            .field("name", &self.name)
            .field("channels", &self.audio.channels())
            .field("frames", &self.frames)
            .field("sample_rate", &self.sample_rate)
            .field("root_note", &self.root_note)
            .finish_non_exhaustive()
    }
}

impl SamplerSound {
    /// Loads up to `max_seconds` of `reader`, which is no longer needed afterwards. The sound
    /// plays on `notes`, at its own speed on `root_note` and faster or slower on the others. It
    /// fades in over `attack_seconds`, and out over `release_seconds` once the key is up.
    ///
    /// Reads and allocates on the calling thread: never call it on the audio thread. Fails with
    /// the reader's error, or with `SYRP-FORMAT-0506` when the audio does not fit in memory.
    /// See [`SamplerSound`] for an example.
    pub fn new(
        name: impl Into<String>,
        reader: &mut dyn AudioReader,
        notes: NoteSet,
        root_note: u8,
        attack_seconds: f32,
        release_seconds: f32,
        max_seconds: f64,
    ) -> Result<Self, FormatsError> {
        let sample_rate = reader.spec().sample_rate();
        // The cast saturates, and gives 0 for a negative or missing length.
        let wanted = (max_seconds * sample_rate).round() as u64;
        let length = wanted.min(reader.length());
        let channels = reader.spec().channel_count().min(2);
        let too_large = || FormatsError::SoundTooLarge {
            channels,
            frames: length,
        };
        let frames = usize::try_from(length).map_err(|_| too_large())?;
        let padded = frames.checked_add(1).ok_or_else(too_large)?;
        let mut audio = AudioBuffer::new(channels, padded).map_err(|_| too_large())?;
        let block = audio.as_block_mut().into_slice_frames(0..frames);
        reader.read(block.into(), 0).map_err(FormatsError::Format)?;
        Ok(Self {
            name: name.into(),
            audio,
            frames,
            sample_rate,
            notes,
            root_note,
            envelope: AdsrParams::new(attack_seconds, 0.0, 1.0, release_seconds),
        })
    }

    /// The name given to [`new`](Self::new).
    ///
    /// ```
    /// fn label(s: &syrp_formats::SamplerSound) -> &str { s.name() }
    /// ```
    #[doc(alias = "getName")]
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The samples of channel `ch`, without padding.
    ///
    /// # Panics
    /// When `ch >= channels()`.
    ///
    /// ```
    /// fn first(s: &syrp_formats::SamplerSound) -> Option<f32> { s.channel(0).first().copied() }
    /// ```
    #[doc(alias = "getAudioData")]
    #[must_use]
    pub fn channel(&self, ch: usize) -> &[f32] {
        &self.audio.channel(ch)[..self.frames]
    }

    /// One for a mono sound, two for a stereo one.
    ///
    /// ```
    /// fn is_stereo(s: &syrp_formats::SamplerSound) -> bool { s.channels() == 2 }
    /// ```
    #[must_use]
    pub fn channels(&self) -> usize {
        self.audio.channels()
    }

    /// The rate the sound was recorded at, in Hz.
    ///
    /// ```
    /// fn seconds(s: &syrp_formats::SamplerSound) -> f64 {
    ///     s.channel(0).len() as f64 / s.sample_rate()
    /// }
    /// ```
    #[must_use]
    pub fn sample_rate(&self) -> f64 {
        self.sample_rate
    }

    /// The notes the sound plays on.
    ///
    /// ```
    /// fn plays_middle_c(s: &syrp_formats::SamplerSound) -> bool { s.notes().contains(60) }
    /// ```
    #[doc(alias = "appliesToNote")]
    #[must_use]
    pub fn notes(&self) -> NoteSet {
        self.notes
    }

    /// The note at which the sound plays at its own speed.
    ///
    /// ```
    /// fn transposes(s: &syrp_formats::SamplerSound) -> bool { s.notes().contains(s.root_note()) }
    /// ```
    #[must_use]
    pub fn root_note(&self) -> u8 {
        self.root_note
    }

    /// Replaces the fades with a full envelope, for notes started from now on.
    ///
    /// ```
    /// use syrp_audio_basics::control::AdsrParams;
    /// fn pluck(s: &mut syrp_formats::SamplerSound) {
    ///     s.set_envelope(AdsrParams::new(0.001, 0.3, 0.0, 0.05));
    /// }
    /// ```
    #[doc(alias = "setEnvelopeParameters")]
    pub fn set_envelope(&mut self, envelope: AdsrParams<f32>) {
        self.envelope = envelope;
    }

    /// Frames of the sound per output frame, for `note` on an output at `output_rate` Hz.
    fn step(&self, note: u8, output_rate: f64) -> f64 {
        let semitones = f64::from(note) - f64::from(self.root_note);
        (semitones / 12.0).exp2() * self.sample_rate / output_rate
    }
}

/// The sounds of an instrument. Cloning is cheap: clones share the sounds.
///
/// A note plays the first sound, in the order given, whose [`NoteSet`] has it (Syrp's choice). A
/// note that no sound has is silent.
///
/// ```
/// use syrp_audio_basics::voice::{VoiceEvent, VoicePool};
/// use syrp_formats::{Sampler, SamplerSound, SamplerVoice};
/// use syrp_simd::F32x8;
/// /// Sixteen voices, rendered eight at a time.
/// fn instrument(
///     sounds: Vec<SamplerSound>,
/// ) -> Result<VoicePool<F32x8, SamplerVoice<F32x8>>, Box<dyn std::error::Error>> {
///     let mut pool = Sampler::new(sounds).pool(16)?;
///     pool.prepare(48_000.0, 512, 2)?;
///     Ok(pool)
/// }
/// ```
#[derive(Debug, Clone)]
pub struct Sampler {
    sounds: Arc<[SamplerSound]>,
}

impl Sampler {
    /// An instrument of `sounds`.
    ///
    /// ```
    /// assert!(syrp_formats::Sampler::new(Vec::new()).sounds().is_empty());
    /// ```
    #[must_use]
    pub fn new(sounds: Vec<SamplerSound>) -> Self {
        Self {
            sounds: sounds.into(),
        }
    }

    /// The sounds, in order.
    ///
    /// ```
    /// use syrp_formats::Sampler;
    /// fn names(s: &Sampler) -> Vec<&str> { s.sounds().iter().map(|x| x.name()).collect() }
    /// ```
    #[must_use]
    pub fn sounds(&self) -> &[SamplerSound] {
        &self.sounds
    }

    /// The sound `note` plays.
    ///
    /// ```
    /// assert!(syrp_formats::Sampler::new(Vec::new()).sound_for_note(60).is_none());
    /// ```
    #[must_use]
    pub fn sound_for_note(&self, note: u8) -> Option<&SamplerSound> {
        self.index_for_note(note).map(|i| &self.sounds[i])
    }

    fn index_for_note(&self, note: u8) -> Option<usize> {
        self.sounds.iter().position(|s| s.notes.contains(note))
    }

    /// A pool of at least `voices` voices that play this instrument. Prepare it before
    /// rendering.
    ///
    /// ```
    /// use syrp_simd::F32x4;
    /// let pool = syrp_formats::Sampler::new(Vec::new()).pool::<F32x4>(6)?;
    /// assert_eq!((pool.voices(), pool.packs()), (6, 2));
    /// # Ok::<(), syrp_audio_basics::voice::VoicePoolError>(())
    /// ```
    pub fn pool<S: VoiceSample>(
        &self,
        voices: usize,
    ) -> Result<VoicePool<S, SamplerVoice<S>>, VoicePoolError> {
        VoicePool::new(voices, |_| SamplerVoice::new(self.clone()))
    }
}

/// The most lanes of any [`VoiceSample`].
const MAX_LANES: usize = 8;

/// One pack of voices that play a [`Sampler`]: one voice for `f32`, eight for `F32x8`.
///
/// A note plays its sound at `2^((note - root) / 12)` times the speed it was recorded at, with
/// linear interpolation, scaled by the velocity and the sound's envelope. It ends when the
/// envelope does or when the sound runs out. A mono sound goes to the first two outputs, and a
/// stereo one to left and right. With a single output a stereo sound is mixed to the mean of its
/// channels, and outputs past the second are silent. The pitch wheel and controllers do nothing.
///
/// Every method but `prepare` is real-time safe. Dropping the last clone of a [`Sampler`], which
/// a voice holds one of, frees the sounds, so drop voices off the audio thread.
///
/// ```
/// use syrp_audio_basics::voice::{NoteStart, Voice};
/// use syrp_formats::{Sampler, SamplerVoice};
/// let mut voice = SamplerVoice::<f32>::new(Sampler::new(Vec::new()));
/// voice.prepare(48_000.0, 64, 2);
/// voice.start(0, &NoteStart::new(1, 60, 1.0));
/// assert!(!voice.active(), "no sound has this note");
/// ```
#[derive(Debug)]
pub struct SamplerVoice<S> {
    sampler: Sampler,
    output_rate: f64,
    lanes: [Lane; MAX_LANES],
    _sample: PhantomData<fn() -> S>,
}

/// One voice. Its place in the sound is `f64`, which no pack holds, and its envelope is scalar
/// because `Adsr` packs cannot return one lane to silence when its voice is stolen.
#[derive(Debug, Clone, Copy)]
struct Lane {
    playing: bool,
    /// Index into the sampler's sounds.
    sound: usize,
    /// The next frame of the sound to play, and how far that moves per output frame.
    position: f64,
    step: f64,
    gain: f32,
    envelope: Adsr<f32>,
}

impl<S: VoiceSample> SamplerVoice<S> {
    /// Silent voices that play `sampler`.
    ///
    /// ```
    /// use syrp_formats::{Sampler, SamplerVoice};
    /// use syrp_simd::F32x8;
    /// fn eight(sampler: &Sampler) -> SamplerVoice<F32x8> { SamplerVoice::new(sampler.clone()) }
    /// ```
    #[must_use]
    pub fn new(sampler: Sampler) -> Self {
        const { assert!(S::LANES <= MAX_LANES) };
        let output_rate = 44_100.0; // until `prepare`
        let idle = Lane {
            playing: false,
            sound: 0,
            position: 0.0,
            step: 0.0,
            gain: 0.0,
            envelope: Adsr::new(output_rate, AdsrParams::new(0.0, 0.0, 1.0, 0.0)),
        };
        Self {
            sampler,
            output_rate,
            lanes: [idle; MAX_LANES],
            _sample: PhantomData,
        }
    }
}

impl<S: VoiceSample> Voice<S> for SamplerVoice<S> {
    fn prepare(&mut self, sample_rate: f64, _max_frames: usize, _out_channels: usize) {
        self.output_rate = sample_rate;
        self.lanes.iter_mut().for_each(|l| l.playing = false);
    }

    fn start(&mut self, lane: usize, note: &NoteStart<'_>) {
        let lane = &mut self.lanes[lane];
        lane.playing = false;
        let Some(index) = self.sampler.index_for_note(note.note()) else {
            return;
        };
        let sound = &self.sampler.sounds[index];
        let mut envelope = Adsr::new(self.output_rate, sound.envelope);
        envelope.note_on(true);
        *lane = Lane {
            playing: sound.frames > 0,
            sound: index,
            position: 0.0,
            step: sound.step(note.note(), self.output_rate),
            gain: note.velocity(),
            envelope,
        };
    }

    fn stop(&mut self, lane: usize, _velocity: f32, allow_tail_off: bool) {
        let lane = &mut self.lanes[lane];
        if allow_tail_off {
            lane.envelope.note_off(true);
        } else {
            lane.playing = false;
        }
    }

    fn render(&mut self, out: &mut [&mut [S]], frames: usize) {
        for i in 0..frames {
            // Gather what each lane plays now, then do the arithmetic for all of them at once.
            let (mut here, mut next) = ([S::zero(); 2], [S::zero(); 2]);
            let (mut fraction, mut gain) = (S::zero(), S::zero());
            for (l, lane) in self.lanes[..S::LANES].iter_mut().enumerate() {
                if !lane.playing {
                    continue;
                }
                let sound = &self.sampler.sounds[lane.sound];
                let at = lane.position as usize; // whole frames; below `sound.frames`
                for ch in 0..2 {
                    let samples = sound.audio.channel(ch.min(sound.audio.channels() - 1));
                    here[ch].set_lane(l, samples[at]);
                    next[ch].set_lane(l, samples[at + 1]);
                }
                fraction.set_lane(l, (lane.position - at as f64) as f32);
                gain.set_lane(l, lane.gain * lane.envelope.next_sample());
                lane.position += lane.step;
                lane.playing = lane.envelope.is_active() && lane.position < sound.frames as f64;
            }
            let play = |ch: usize| (here[ch] + (next[ch] - here[ch]) * fraction) * gain;
            match out {
                [] => {}
                [mono] => mono[i] = (play(0) + play(1)) * S::splat(0.5),
                [left, right, rest @ ..] => {
                    left[i] = play(0);
                    right[i] = play(1);
                    rest.iter_mut().for_each(|ch| ch[i] = S::zero());
                }
            }
        }
    }

    fn active(&self) -> S::Mask {
        let mut playing = S::zero();
        for (l, lane) in self.lanes[..S::LANES].iter().enumerate() {
            playing.set_lane(l, f32::from(u8::from(lane.playing)));
        }
        playing.simd_gt(S::zero())
    }
}
