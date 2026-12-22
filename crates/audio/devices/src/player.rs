// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`AudioSourcePlayer`]: plays an [`AudioSource`] on a device.

use std::fmt;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_audio_basics::sources::{AudioSource, AudioSourceChannelInfo};
use syrp_device_api::{AudioCallback, AudioDeviceSetup, DeviceRtCtx};
use syrp_rt::{AtomicF32, HandoffReader};

use crate::exclusive::{Exclusive, Swap, use_latest};

type BoxedSource = Box<dyn AudioSource>;
/// A source, or `None` if there is none or it has been taken out.
type Slot = Exclusive<Option<BoxedSource>>;

struct Control {
    slot: Swap<Slot>,
    has_source: bool,
    /// Block size and sample rate, between prepare and release.
    prepared: Option<(usize, f64)>,
}

struct Shared {
    /// Not for the audio thread.
    control: Mutex<Control>,
    gain: AtomicF32,
}

impl Shared {
    /// Everything stays consistent if a source panics under the lock, so poisoning is ignored.
    fn control(&self) -> MutexGuard<'_, Control> {
        self.control.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Changes what an [`AudioSourcePlayer`] plays, and how loud, while it plays.
///
/// Clones control the same player. Use it on any thread but the audio thread.
/// ```
/// use syrp_audio_basics::sources::ToneGeneratorAudioSource;
/// let (player, _callback) = syrp_devices::AudioSourcePlayer::new();
/// player.set_source(Some(Box::new(ToneGeneratorAudioSource::new())));
/// player.set_gain(0.5);
/// ```
#[derive(Clone)]
pub struct PlayerHandle {
    shared: Arc<Shared>,
}

impl PlayerHandle {
    /// Plays `source` from the next block on, or nothing, and gives back the last source. If a
    /// device is running, the new source is prepared first and the last one is released, both
    /// in this call. Waits for the audio thread to finish its current block, if it is in one.
    /// ```
    /// use syrp_audio_basics::sources::ToneGeneratorAudioSource;
    /// let (player, _callback) = syrp_devices::AudioSourcePlayer::new();
    /// let tone = Box::new(ToneGeneratorAudioSource::new());
    /// assert!(player.set_source(Some(tone)).is_none());
    /// assert!(player.set_source(None).is_some());
    /// ```
    #[doc(alias = "setSource")]
    pub fn set_source(&self, mut source: Option<BoxedSource>) -> Option<BoxedSource> {
        let mut control = self.shared.control();
        let prepared = control.prepared;
        if let (Some(source), Some((frames, sample_rate))) = (&mut source, prepared) {
            source.prepare_to_play(frames, sample_rate);
        }
        control.has_source = source.is_some();
        let old = control.slot.replace(Exclusive::new(source));
        let mut old = old.with(Option::take)?;
        if prepared.is_some() {
            old.release_resources();
        }
        Some(old)
    }

    /// Whether the player has a source.
    /// ```
    /// assert!(!syrp_devices::AudioSourcePlayer::new().0.has_source());
    /// ```
    #[doc(alias = "getCurrentSource")]
    #[must_use]
    pub fn has_source(&self) -> bool {
        self.shared.control().has_source
    }

    /// Multiplies the source's output by `gain`, which is 1 at first. A playing source moves
    /// to it evenly over the next block.
    /// ```
    /// let (player, _callback) = syrp_devices::AudioSourcePlayer::new();
    /// player.set_gain(0.5);
    /// assert_eq!(player.gain(), 0.5);
    /// ```
    #[doc(alias = "setGain")]
    pub fn set_gain(&self, gain: f32) {
        self.shared.gain.store(gain, Ordering::Relaxed);
    }

    /// The gain set last.
    /// ```
    /// assert_eq!(syrp_devices::AudioSourcePlayer::new().0.gain(), 1.0);
    /// ```
    #[doc(alias = "getGain")]
    #[must_use]
    pub fn gain(&self) -> f32 {
        self.shared.gain.load(Ordering::Relaxed)
    }
}

impl fmt::Debug for PlayerHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlayerHandle")
            .field("gain", &self.gain())
            .finish_non_exhaustive()
    }
}

/// An audio callback that plays an [`AudioSource`].
///
/// [`new`](Self::new) returns it with the [`PlayerHandle`] that gives it a source. Register it
/// with [`add_audio_callback`](crate::AudioDeviceManager::add_audio_callback). The source is
/// prepared when a device starts and released when it stops, and plays into all of the device's
/// output channels. The blocks it is asked to fill hold the device's input, channel by channel,
/// for sources that process it.
///
/// ```
/// use syrp_audio_basics::sources::ToneGeneratorAudioSource;
/// use syrp_device_api::fake::{FakeAudioDeviceType, FakeAudioSpec};
/// use syrp_devices::{AudioDeviceManager, AudioSourcePlayer};
/// # use syrp_loop_api::{ManualLoop, MessageLoop};
/// # let lp = ManualLoop::new();
/// # lp.with_token(|mt| {
/// # let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
/// # let backend = FakeAudioDeviceType::new();
/// # backend.add_device(FakeAudioSpec::new("Built-in", 0, 2));
/// # manager.add_device_type(mt, Box::new(backend))?;
/// manager.initialise(mt, 0, 2, None, true, None, None)?;
/// let (player, callback) = AudioSourcePlayer::new();
/// manager.add_audio_callback(mt, Box::new(callback));
/// player.set_source(Some(Box::new(ToneGeneratorAudioSource::new())));
/// # Ok::<(), syrp_devices::DevicesError>(()) }).unwrap();
/// ```
pub struct AudioSourcePlayer {
    shared: Arc<Shared>,
    slot: HandoffReader<Arc<Slot>>,
    /// The gain at the end of the last block.
    gain: f32,
}

impl AudioSourcePlayer {
    /// A player without a source, and the handle that controls it.
    /// ```
    /// let (player, callback) = syrp_devices::AudioSourcePlayer::new();
    /// ```
    #[must_use]
    pub fn new() -> (PlayerHandle, AudioSourcePlayer) {
        let (slot, reader) = Swap::new(Slot::default());
        let shared = Arc::new(Shared {
            control: Mutex::new(Control {
                slot,
                has_source: false,
                prepared: None,
            }),
            gain: AtomicF32::new(1.0),
        });
        let handle = PlayerHandle {
            shared: Arc::clone(&shared),
        };
        let player = AudioSourcePlayer {
            shared,
            slot: reader,
            gain: 1.0,
        };
        (handle, player)
    }

    /// Prepares the source, for use without a device. A device does this when it starts.
    /// ```
    /// let (_, mut callback) = syrp_devices::AudioSourcePlayer::new();
    /// callback.prepare_to_play(48_000.0, 512);
    /// ```
    #[doc(alias = "prepareToPlay")]
    pub fn prepare_to_play(&mut self, sample_rate: f64, block_size: usize) {
        let mut control = self.shared.control();
        control.prepared = Some((block_size, sample_rate));
        self.gain = self.shared.gain.load(Ordering::Relaxed);
        control.slot.current().with(|source| {
            if let Some(source) = source {
                source.prepare_to_play(block_size, sample_rate);
            }
        });
    }
}

impl AudioCallback for AudioSourcePlayer {
    fn about_to_start(&mut self, setup: &AudioDeviceSetup) {
        self.prepare_to_play(setup.sample_rate(), setup.buffer_size() as usize);
    }

    fn process(
        &mut self,
        input: AudioBlock<'_, f32>,
        mut output: AudioBlockMut<'_, f32>,
        _rt: &mut DeviceRtCtx<'_>,
    ) {
        for channel in 0..output.channels() {
            let out = output.channel_mut(channel);
            match channel < input.channels() {
                true => out.copy_from_slice(input.channel(channel)),
                false => out.fill(0.0),
            }
        }
        let played = use_latest(&mut self.slot, |slot| {
            let play = |source: &mut Option<BoxedSource>| {
                let source = source.as_mut()?;
                source.get_next_audio_block(&mut AudioSourceChannelInfo::whole(output.reborrow()));
                Some(())
            };
            slot.try_with(play).flatten().is_some()
        });
        let gain = self.shared.gain.load(Ordering::Relaxed);
        match played {
            true => ramp(output, self.gain, gain),
            false => output.fill(0.0),
        }
        self.gain = gain;
    }

    fn stopped(&mut self) {
        let mut control = self.shared.control();
        control.prepared = None;
        control.slot.current().with(|source| {
            if let Some(source) = source {
                source.release_resources();
            }
        });
    }
}

impl fmt::Debug for AudioSourcePlayer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AudioSourcePlayer").finish_non_exhaustive()
    }
}

/// Multiplies frame `i` of `n` by `from + (to - from) * i / n`, as
/// [`AudioBuffer::apply_gain_ramp`](syrp_audio_basics::AudioBuffer::apply_gain_ramp) does.
pub(crate) fn ramp(mut block: AudioBlockMut<'_, f32>, from: f32, to: f32) {
    if from == 1.0 && to == 1.0 {
        return;
    }
    let step = (to - from) / block.frames() as f32;
    for channel in 0..block.channels() {
        for (i, y) in block.channel_mut(channel).iter_mut().enumerate() {
            *y *= from + step * i as f32;
        }
    }
}
