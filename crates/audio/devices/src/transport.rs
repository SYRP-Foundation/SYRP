// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`AudioTransportSource`]: plays, stops and seeks a [`PositionableAudioSource`].
//!
//! Each source gets a [`Deck`], which holds everything the two threads say to each other about
//! it, so nothing about one source is ever taken for the next one's. The audio thread works on
//! the [`Playback`] inside; the handle only reads and writes the atomics around it.

use std::fmt;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use syrp_audio_basics::AudioBuffer;
use syrp_audio_basics::sources::{
    AudioSource, AudioSourceChannelInfo, MAX_RESAMPLING_RATIO, MemoryAudioSource,
    PositionableAudioSource, ResamplingAudioSource, SourceError,
};
use syrp_events::{ChangeBroadcaster, Subscription, Timer};
use syrp_loop_api::{MessageLoop, MessageThread, TaskSender};
use syrp_rt::{AtomicF32, AtomicF64, HandoffReader};

use crate::exclusive::{Exclusive, Swap, use_latest};
use crate::player::ramp;

type BoxedSource = Box<dyn PositionableAudioSource>;

/// After `stop`, the sound fades out over at most this many frames.
const FADE: usize = 256;
/// How often the message thread looks whether the stream has ended, while it plays.
const POLL: Duration = Duration::from_millis(20);
/// Positions this close, in frames, are the same: rounding errors stay far below it.
const SAME: f64 = 1e-6;
/// `Deck::seek` when there is nothing to do: a NaN, which no position is.
const NO_SEEK: u64 = u64::MAX;

/// One source and its state. Positions and lengths are in frames of the source.
#[derive(Default)]
struct Deck {
    /// The source, or `None` if there is none or it has been taken out.
    playback: Exclusive<Option<Playback>>,
    /// Whether there was a source.
    loaded: bool,
    /// The sample rate to correct for, or 0 to play frame by frame.
    source_rate: f64,
    playing: AtomicBool,
    finished: AtomicBool,
    /// What the user asked for; the audio thread passes it on.
    looping: AtomicBool,
    length: AtomicI64,
    position: AtomicF64,
    /// Where to go, in seconds as the bits of an `f64`, or [`NO_SEEK`].
    seek: AtomicU64,
}

impl Deck {
    /// The source's frames per second, or 0 while that is not known.
    fn rate(&self, playback_rate: f64) -> f64 {
        match self.source_rate > 0.0 {
            true => self.source_rate,
            false => playback_rate,
        }
    }

    /// How many source frames each frame of the output takes.
    fn ratio(&self, playback_rate: f64) -> f64 {
        match self.source_rate > 0.0 && playback_rate > 0.0 {
            true => (self.source_rate / playback_rate).min(MAX_RESAMPLING_RATIO),
            false => 1.0,
        }
    }

    fn length(&self) -> f64 {
        self.length.load(Ordering::Relaxed).max(0) as f64
    }

    /// Where the next block starts, counting a seek that is still to be done.
    fn next_position(&self, playback_rate: f64) -> f64 {
        // Acquire: once a seek is seen as done, so is the position it led to.
        let seek = self.seek.load(Ordering::Acquire);
        match seek == NO_SEEK {
            true => self.position.load(Ordering::Relaxed),
            false => (f64::from_bits(seek) * self.rate(playback_rate)).min(self.length()),
        }
    }
}

/// The audio thread's side of a source.
struct Playback {
    /// Bypassed at a ratio of 1.
    source: ResamplingAudioSource<BoxedSource>,
    ratio: f64,
    prepared: bool,
    looping: bool,
    /// The position is `start`, plus `ratio` for each of the `played` frames since.
    start: f64,
    played: u64,
    /// Whether the last block ended with sound that needs fading out on a stop.
    sounding: bool,
    /// The gain at the end of the last block.
    gain: f32,
}

impl Playback {
    /// The position, without regard to the end.
    fn raw_position(&self) -> f64 {
        self.start + self.played as f64 * self.ratio
    }

    fn position(&mut self) -> f64 {
        let length = self.source.input_mut().total_length().max(0) as f64;
        match self.looping && length > 0.0 {
            true => self.raw_position().rem_euclid(length),
            false => self.raw_position().min(length),
        }
    }

    /// Continues at `position`. RT-safe.
    fn go_to(&mut self, deck: &Deck, position: f64) {
        let length = self.source.input_mut().total_length();
        let frame = position.round().clamp(0.0, length.max(0) as f64);
        self.source.input_mut().set_next_read_position(frame as i64);
        self.source.flush_buffers();
        (self.start, self.played) = (frame, 0);
        self.publish(deck);
    }

    fn set_looping(&mut self, deck: &Deck, looping: bool) {
        (self.start, self.played) = (self.position(), 0);
        self.source.input_mut().set_looping(looping);
        self.looping = self.source.input_mut().is_looping();
        if self.looping != looping {
            // It cannot. A newer wish stays.
            let (relaxed, looping_now) = (Ordering::Relaxed, self.looping);
            let _ = deck
                .looping
                .compare_exchange(looping, looping_now, relaxed, relaxed);
        }
    }

    fn publish(&mut self, deck: &Deck) {
        let length = self.source.input_mut().total_length();
        deck.length.store(length, Ordering::Relaxed);
        deck.position.store(self.position(), Ordering::Relaxed);
    }

    /// Does what the handle asked for since the last block.
    fn follow(&mut self, deck: &Deck, playback_rate: f64) {
        let seek = deck.seek.load(Ordering::Acquire);
        if seek != NO_SEEK {
            self.go_to(deck, f64::from_bits(seek) * deck.rate(playback_rate));
            // Fails if there is a newer one, which the next block does.
            let (done, newer) = (Ordering::Release, Ordering::Relaxed);
            let _ = deck.seek.compare_exchange(seek, NO_SEEK, done, newer);
        }
        let looping = deck.looping.load(Ordering::Relaxed);
        if looping != self.looping {
            self.set_looping(deck, looping);
        }
    }

    fn prepare(&mut self, deck: &Deck, block_size: usize, playback_rate: f64) {
        let position = self.position();
        self.ratio = deck.ratio(playback_rate);
        if self.ratio == 1.0 {
            let source = self.source.input_mut();
            source.prepare_to_play(block_size, playback_rate);
        } else {
            let set = self.source.set_resampling_ratio(self.ratio);
            set.expect("the ratio is above 0 and at most the limit");
            self.source.prepare_to_play(block_size, playback_rate);
        }
        (self.prepared, self.sounding) = (true, false);
        self.go_to(deck, position); // back from the look-ahead
    }

    fn release(&mut self) {
        (self.start, self.played) = (self.position(), 0);
        (self.prepared, self.sounding) = (false, false);
        self.source.release_resources();
    }

    /// Plays the next frames, going from the last block's gain to `gain`.
    fn play(&mut self, deck: &Deck, info: &mut AudioSourceChannelInfo<'_>, gain: f32) {
        match self.ratio == 1.0 {
            true => self.source.input_mut().get_next_audio_block(info),
            false => self.source.get_next_audio_block(info),
        }
        self.played += info.frames() as u64;
        self.publish(deck);
        ramp(info.active_region(), self.gain, gain);
        self.gain = gain;
    }

    fn render(
        &mut self,
        deck: &Deck,
        info: &mut AudioSourceChannelInfo<'_>,
        gain: f32,
        playback_rate: f64,
    ) {
        if !self.prepared {
            return info.clear_active_region();
        }
        let playing = deck.playing.load(Ordering::Acquire);
        if !playing && self.sounding {
            // Before a seek, so that the fade continues the sound that was playing.
            let fade = info.frames().min(FADE);
            self.play(deck, &mut info.slice(0..fade), 0.0);
            info.slice(fade..info.frames()).clear_active_region();
            self.sounding = false;
            return self.follow(deck, playback_rate);
        }
        self.follow(deck, playback_rate);
        if !playing {
            return info.clear_active_region();
        }
        if !self.sounding {
            self.gain = gain;
        }
        self.play(deck, info, gain);
        self.sounding = true;
        let length = self.source.input_mut().total_length() as f64;
        if !self.looping && self.raw_position() + SAME >= length {
            self.sounding = false;
            // Set first, so whoever sees that it stopped also sees why.
            deck.finished.store(true, Ordering::Relaxed);
            if !deck.playing.swap(false, Ordering::AcqRel) {
                deck.finished.store(false, Ordering::Relaxed); // stopped by hand meanwhile
            }
        }
    }
}

struct Control {
    deck: Swap<Deck>,
    /// Block size and sample rate, between prepare and release.
    prepared: Option<(usize, f64)>,
}

struct Shared {
    /// Not for the audio thread.
    control: Mutex<Control>,
    gain: AtomicF32,
    /// The rate of the last prepare, or 0 before the first.
    playback_rate: AtomicF64,
}

impl Shared {
    /// Everything stays consistent if a source panics under the lock, so poisoning is ignored.
    fn control(&self) -> MutexGuard<'_, Control> {
        self.control.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn deck(&self) -> Arc<Deck> {
        Arc::clone(self.control().deck.current())
    }

    fn playback_rate(&self) -> f64 {
        self.playback_rate.load(Ordering::Relaxed)
    }
}

struct Inner {
    shared: Arc<Shared>,
    changes: ChangeBroadcaster,
    /// Runs while the transport plays.
    end_check: Timer,
}

impl Inner {
    fn check_for_end(&self, mt: &MessageThread<'_>) {
        let deck = self.shared.deck();
        if !deck.playing.load(Ordering::Acquire) {
            // Not by `stop` or `set_source`: they stop the timer.
            self.end_check.stop(mt);
            self.changes.send_now(mt, ());
        }
    }
}

/// Controls an [`AudioTransportSource`] from the message thread.
///
/// Clones control the same transport. Times are in seconds of the source, and none of these
/// methods waits for the audio thread, except [`set_source`](Self::set_source).
/// ```
/// use std::time::Duration;
/// use syrp_audio_basics::{AudioBuffer, sources::*};
/// use syrp_devices::AudioTransportSource;
/// use syrp_loop_api::{ManualLoop, MessageLoop};
/// let lp = ManualLoop::new();
/// lp.with_token(|mt| {
///     let (transport, mut source) = AudioTransportSource::new(mt, lp.task_sender());
///     let clip = MemoryAudioSource::new(AudioBuffer::new(2, 48_000)?, false);
///     transport.set_source(mt, Some(Box::new(clip)), 48_000.0, 2)?;
///     assert_eq!(transport.length_in_seconds(), 1.0);
///     transport.set_position(0.5);
///     transport.start(&lp, mt);
///
///     // An `AudioSourcePlayer` does this on a device.
///     source.prepare_to_play(480, 48_000.0);
///     let mut block = AudioBuffer::new(2, 480)?;
///     source.get_next_audio_block(&mut AudioSourceChannelInfo::whole(block.as_block_mut()));
///     assert_eq!(transport.current_position(), 0.51);
///     Ok::<(), Box<dyn std::error::Error>>(())
/// })?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone)]
pub struct TransportHandle {
    inner: Rc<Inner>,
}

impl TransportHandle {
    /// Stops, and changes to `source` at position 0, or to none. Gives back the last source.
    ///
    /// With a `source_sample_rate`, the source is resampled if it is played at another rate,
    /// with its first `max_channels` channels. With 0, it is played frame by frame at any
    /// rate, and its times are only known once the transport has been prepared.
    ///
    /// If the transport is prepared, the new source is prepared first and the last one is
    /// released, both in this call. Waits for the audio thread to finish its current block, if
    /// it is in one.
    ///
    /// The audio thread reads and seeks the source itself, so a source that reads a file would
    /// block it. Wrap such a source in one that reads ahead on another thread first, such as
    /// `syrp_formats::BufferingAudioSource`.
    ///
    /// # Errors
    /// [`SourceError::TooManyChannels`] above 256 channels. Nothing changes, but the new source
    /// is dropped.
    ///
    /// # Panics
    /// If `source_sample_rate` is negative or not finite.
    /// ```
    /// # use syrp_audio_basics::{AudioBuffer, sources::MemoryAudioSource};
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let (transport, _source) = syrp_devices::AudioTransportSource::new(mt, lp.task_sender());
    /// let clip = MemoryAudioSource::new(AudioBuffer::new(1, 22_050)?, false);
    /// transport.set_source(mt, Some(Box::new(clip)), 44_100.0, 1)?;
    /// assert_eq!(transport.length_in_seconds(), 0.5);
    /// assert!(transport.set_source(mt, None, 0.0, 0)?.is_some());
    /// # Ok::<(), Box<dyn std::error::Error>>(()) }).unwrap();
    /// ```
    #[doc(alias = "setSource")]
    pub fn set_source(
        &self,
        mt: &MessageThread<'_>,
        source: Option<BoxedSource>,
        source_sample_rate: f64,
        max_channels: usize,
    ) -> Result<Option<BoxedSource>, SourceError> {
        assert!(
            source_sample_rate >= 0.0 && source_sample_rate.is_finite(),
            "a sample rate must be 0 or more and finite"
        );
        let mut deck = Deck {
            loaded: source.is_some(),
            source_rate: source_sample_rate,
            seek: AtomicU64::new(NO_SEEK),
            ..Deck::default()
        };
        let mut control = self.inner.shared.control();
        if let Some(source) = source {
            let looping = source.is_looping();
            deck.looping = AtomicBool::new(looping);
            let mut playback = Playback {
                source: ResamplingAudioSource::new(source, max_channels)?,
                ratio: 1.0,
                prepared: false,
                looping,
                start: 0.0,
                played: 0,
                sounding: false,
                gain: 1.0,
            };
            playback.go_to(&deck, 0.0);
            if let Some((block_size, playback_rate)) = control.prepared {
                playback.prepare(&deck, block_size, playback_rate);
            }
            deck.playback = Exclusive::new(Some(playback));
        }
        let old = control.deck.replace(deck);
        // It was playing, or it has ended and nobody has been told yet.
        if self.inner.end_check.is_running() {
            self.inner.end_check.stop(mt);
            self.inner.changes.send(());
        }
        let Some(mut old) = old.playback.with(Option::take) else {
            return Ok(None);
        };
        if old.prepared {
            old.release();
        }
        let nothing = MemoryAudioSource::new(AudioBuffer::default(), false);
        let source = std::mem::replace(old.source.input_mut(), Box::new(nothing));
        Ok(Some(source))
    }

    /// Starts playing from the current position, if there is a source and it is not playing.
    ///
    /// The transport's listeners are told of the end of the stream by a timer on `lp`, which
    /// runs while the transport plays.
    /// ```
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let (transport, _source) = syrp_devices::AudioTransportSource::new(mt, lp.task_sender());
    /// transport.start(&lp, mt);
    /// assert!(!transport.is_playing()); // there is no source
    /// # });
    /// ```
    pub fn start(&self, lp: &dyn MessageLoop, mt: &MessageThread<'_>) {
        let deck = self.inner.shared.deck();
        if !deck.loaded || deck.playing.load(Ordering::Acquire) {
            return;
        }
        deck.finished.store(false, Ordering::Relaxed);
        deck.playing.store(true, Ordering::Release);
        self.inner.end_check.start(lp, mt, POLL);
        self.inner.changes.send(());
    }

    /// Stops playing, if it is. The sound fades out over up to 256 frames, by which the
    /// position moves on.
    /// ```
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let (transport, _source) = syrp_devices::AudioTransportSource::new(mt, lp.task_sender());
    /// transport.stop(mt);
    /// assert!(!transport.is_playing());
    /// # });
    /// ```
    pub fn stop(&self, mt: &MessageThread<'_>) {
        if self
            .inner
            .shared
            .deck()
            .playing
            .swap(false, Ordering::AcqRel)
        {
            self.inner.end_check.stop(mt);
            self.inner.changes.send(());
        }
    }

    /// Whether the transport is playing. It stays so while its device is stopped or changed.
    /// ```
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let (transport, _source) = syrp_devices::AudioTransportSource::new(mt, lp.task_sender());
    /// assert!(!transport.is_playing());
    /// # });
    /// ```
    #[doc(alias = "isPlaying")]
    #[must_use]
    pub fn is_playing(&self) -> bool {
        self.inner.shared.deck().playing.load(Ordering::Acquire)
    }

    /// Whether the transport stopped because the source came to its end. Starting it again or
    /// changing the source resets this.
    /// ```
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let (transport, _source) = syrp_devices::AudioTransportSource::new(mt, lp.task_sender());
    /// assert!(!transport.has_stream_finished());
    /// # });
    /// ```
    #[doc(alias = "hasStreamFinished")]
    #[must_use]
    pub fn has_stream_finished(&self) -> bool {
        let deck = self.inner.shared.deck();
        !deck.playing.load(Ordering::Acquire) && deck.finished.load(Ordering::Relaxed)
    }

    /// Makes the next block start at `seconds`, or at the nearest end of the source. Playing or
    /// not, that does not change.
    /// ```
    /// # use syrp_audio_basics::{AudioBuffer, sources::MemoryAudioSource};
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let (transport, _source) = syrp_devices::AudioTransportSource::new(mt, lp.task_sender());
    /// # let clip = MemoryAudioSource::new(AudioBuffer::new(1, 1000)?, false);
    /// transport.set_source(mt, Some(Box::new(clip)), 1000.0, 1)?;
    /// transport.set_position(0.25);
    /// assert_eq!(transport.current_position(), 0.25);
    /// # Ok::<(), Box<dyn std::error::Error>>(()) }).unwrap();
    /// ```
    #[doc(alias = "setPosition")]
    pub fn set_position(&self, seconds: f64) {
        let seconds = seconds.max(0.0); // also takes care of NaN
        let deck = self.inner.shared.deck();
        deck.seek.store(seconds.to_bits(), Ordering::Release);
    }

    /// Where the next block starts, in seconds.
    /// ```
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let (transport, _source) = syrp_devices::AudioTransportSource::new(mt, lp.task_sender());
    /// assert_eq!(transport.current_position(), 0.0);
    /// # });
    /// ```
    #[doc(alias = "getCurrentPosition")]
    #[must_use]
    pub fn current_position(&self) -> f64 {
        self.seconds(Deck::next_position)
    }

    /// The length of the source in seconds, or 0 without one.
    /// ```
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let (transport, _source) = syrp_devices::AudioTransportSource::new(mt, lp.task_sender());
    /// assert_eq!(transport.length_in_seconds(), 0.0);
    /// # });
    /// ```
    #[doc(alias = "getLengthInSeconds")]
    #[must_use]
    pub fn length_in_seconds(&self) -> f64 {
        self.seconds(|deck, _| deck.length())
    }

    fn seconds(&self, frames: impl FnOnce(&Deck, f64) -> f64) -> f64 {
        let deck = self.inner.shared.deck();
        let playback_rate = self.inner.shared.playback_rate();
        match deck.rate(playback_rate) {
            rate if rate > 0.0 => frames(&deck, playback_rate) / rate,
            _ => 0.0,
        }
    }

    /// Asks the source to play in a loop, or to stop looping, from the next block on. A source
    /// that cannot loop ignores it.
    /// ```
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let (transport, _source) = syrp_devices::AudioTransportSource::new(mt, lp.task_sender());
    /// transport.set_looping(true);
    /// # });
    /// ```
    #[doc(alias = "setLooping")]
    pub fn set_looping(&self, looping: bool) {
        let deck = self.inner.shared.deck();
        deck.looping.store(looping, Ordering::Relaxed);
    }

    /// Multiplies the output by `gain`, which is 1 at first. While playing, the transport moves
    /// to it evenly over the next block.
    /// ```
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let (transport, _source) = syrp_devices::AudioTransportSource::new(mt, lp.task_sender());
    /// transport.set_gain(0.5);
    /// assert_eq!(transport.gain(), 0.5);
    /// # });
    /// ```
    #[doc(alias = "setGain")]
    pub fn set_gain(&self, gain: f32) {
        self.inner.shared.gain.store(gain, Ordering::Relaxed);
    }

    /// The gain set last.
    /// ```
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let (transport, _source) = syrp_devices::AudioTransportSource::new(mt, lp.task_sender());
    /// assert_eq!(transport.gain(), 1.0);
    /// # });
    /// ```
    #[doc(alias = "getGain")]
    #[must_use]
    pub fn gain(&self) -> f32 {
        self.inner.shared.gain.load(Ordering::Relaxed)
    }

    /// Calls `listener` on the message thread after the transport started, stopped or came to
    /// the end of the stream, until the returned [`Subscription`] is dropped. Several changes in
    /// a row are reported once.
    /// ```
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let (transport, _source) = syrp_devices::AudioTransportSource::new(mt, lp.task_sender());
    /// let _subscription = transport.add_change_listener(mt, |_mt| println!("update the buttons"));
    /// # });
    /// ```
    #[doc(alias = "addChangeListener")]
    pub fn add_change_listener(
        &self,
        mt: &MessageThread<'_>,
        mut listener: impl FnMut(&MessageThread<'_>) + 'static,
    ) -> Subscription {
        self.inner.changes.subscribe(mt, move |mt, ()| listener(mt))
    }
}

impl fmt::Debug for TransportHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransportHandle")
            .field("is_playing", &self.is_playing())
            .field("current_position", &self.current_position())
            .finish_non_exhaustive()
    }
}

/// An audio source that plays another one, which can be started, stopped and moved in.
///
/// [`new`](Self::new) returns it with the [`TransportHandle`] that controls it. Give it to an
/// [`AudioSourcePlayer`](crate::AudioSourcePlayer) or any other user of a source. It is silent
/// unless it plays, and it never locks, allocates or frees on the audio thread. Drop it off the
/// audio thread.
///
/// As a [`PositionableAudioSource`], it counts in frames of its output, after resampling. It
/// learns of a new source when it is prepared and at each block; the handle knows at once.
/// ```
/// use syrp_devices::{AudioSourcePlayer, AudioTransportSource};
/// use syrp_loop_api::{ManualLoop, MessageLoop};
/// let lp = ManualLoop::new();
/// lp.with_token(|mt| {
///     let (transport, source) = AudioTransportSource::new(mt, lp.task_sender());
///     let (player, callback) = AudioSourcePlayer::new();
///     player.set_source(Some(Box::new(source)));
///     // Register `callback` with the device manager, and give `transport` a source.
/// });
/// ```
pub struct AudioTransportSource {
    shared: Arc<Shared>,
    deck: HandoffReader<Arc<Deck>>,
}

impl AudioTransportSource {
    /// A transport without a source, and the handle that controls it. Changes are reported on
    /// the loop `sender` posts to.
    /// ```
    /// use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let lp = ManualLoop::new();
    /// let (transport, source) =
    ///     lp.with_token(|mt| syrp_devices::AudioTransportSource::new(mt, lp.task_sender()));
    /// ```
    #[must_use]
    pub fn new(
        _mt: &MessageThread<'_>,
        sender: TaskSender,
    ) -> (TransportHandle, AudioTransportSource) {
        let (deck, reader) = Swap::new(Deck {
            seek: AtomicU64::new(NO_SEEK),
            ..Deck::default()
        });
        let shared = Arc::new(Shared {
            control: Mutex::new(Control {
                deck,
                prepared: None,
            }),
            gain: AtomicF32::new(1.0),
            playback_rate: AtomicF64::new(0.0),
        });
        let inner = Rc::new_cyclic(|inner: &Weak<Inner>| {
            let inner = inner.clone();
            Inner {
                shared: Arc::clone(&shared),
                changes: ChangeBroadcaster::new(sender),
                end_check: Timer::new(move |mt| {
                    if let Some(inner) = inner.upgrade() {
                        inner.check_for_end(mt);
                    }
                }),
            }
        });
        let source = AudioTransportSource {
            shared,
            deck: reader,
        };
        (TransportHandle { inner }, source)
    }
}

impl AudioSource for AudioTransportSource {
    fn prepare_to_play(&mut self, samples_per_block_expected: usize, sample_rate: f64) {
        let mut control = self.shared.control();
        control.prepared = Some((samples_per_block_expected, sample_rate));
        self.deck.latest();
        self.shared
            .playback_rate
            .store(sample_rate, Ordering::Relaxed);
        let deck = control.deck.current();
        deck.playback.with(|playback| {
            if let Some(playback) = playback {
                playback.prepare(deck, samples_per_block_expected, sample_rate);
            }
        });
    }

    fn release_resources(&mut self) {
        let mut control = self.shared.control();
        control.prepared = None;
        control.deck.current().playback.with(|playback| {
            if let Some(playback) = playback {
                playback.release();
            }
        });
    }

    fn get_next_audio_block(&mut self, info: &mut AudioSourceChannelInfo<'_>) {
        let gain = self.shared.gain.load(Ordering::Relaxed);
        let playback_rate = self.shared.playback_rate();
        let rendered = use_latest(&mut self.deck, |deck| {
            let render = |playback: &mut Option<Playback>| {
                playback.as_mut()?.render(deck, info, gain, playback_rate);
                Some(())
            };
            deck.playback.try_with(render).flatten().is_some()
        });
        if !rendered {
            info.clear_active_region();
        }
    }
}

impl PositionableAudioSource for AudioTransportSource {
    fn set_next_read_position(&mut self, position: i64) {
        let playback_rate = self.shared.playback_rate();
        use_latest(&mut self.deck, |deck| {
            let go = |playback: &mut Option<Playback>| {
                deck.seek.store(NO_SEEK, Ordering::Relaxed);
                let position = position as f64 * deck.ratio(playback_rate);
                playback.as_mut()?.go_to(deck, position);
                Some(())
            };
            deck.playback.try_with(go).flatten().is_some()
        });
    }

    fn next_read_position(&self) -> i64 {
        let (deck, playback_rate) = (self.deck.current(), self.shared.playback_rate());
        (deck.next_position(playback_rate) / deck.ratio(playback_rate)).round() as i64
    }

    fn total_length(&self) -> i64 {
        let (deck, playback_rate) = (self.deck.current(), self.shared.playback_rate());
        (deck.length() / deck.ratio(playback_rate) - SAME).ceil() as i64
    }

    fn is_looping(&self) -> bool {
        self.deck.current().looping.load(Ordering::Relaxed)
    }

    fn set_looping(&mut self, should_loop: bool) {
        // The next block passes it on.
        let deck = self.deck.latest();
        deck.looping.store(should_loop, Ordering::Relaxed);
    }
}

impl fmt::Debug for AudioTransportSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AudioTransportSource")
            .finish_non_exhaustive()
    }
}
