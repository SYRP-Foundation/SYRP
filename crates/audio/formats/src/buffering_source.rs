// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`BufferingAudioSource`].

use std::fmt;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicU32, Ordering, fence};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use syrp_audio_basics::AudioBuffer;
use syrp_audio_basics::sources::{AudioSource, AudioSourceChannelInfo, PositionableAudioSource};
use syrp_thread::{Slice, TimeSliceClient, TimeSliceThread};

use crate::FormatsError;
use crate::buffering_reader::{IDLE, block_layout};

/// The longest a prefilling `prepare_to_play` waits, so that a background thread that is not
/// running cannot hang the caller.
const PREFILL_LIMIT: Duration = Duration::from_secs(5);

/// Positions are kept within this distance of zero, so that block arithmetic cannot overflow.
const FURTHEST: i64 = 1 << 62;

/// Plays another source through a buffer that a background thread keeps filled, so that a
/// source that does I/O or heavy decoding can play on the audio thread.
///
/// The wrapped source is only ever called on the background thread, after [`new`](Self::new)
/// has asked for its length and loop mode. On the audio thread,
/// [`get_next_audio_block`](AudioSource::get_next_audio_block),
/// [`set_next_read_position`](PositionableAudioSource::set_next_read_position) and
/// [`set_looping`](PositionableAudioSource::set_looping) use atomics only: they do not lock,
/// allocate or free. Frames that are not loaded yet are silent, never audio from another
/// position, and the read position moves on past them (Syrp's choice). After a jump the buffer
/// fills again from the new position; the background thread notices within a few milliseconds.
///
/// `prepare_to_play`, `release_resources` and dropping the source belong off the audio thread.
/// The wrapped source is prepared, released and dropped by the background thread on its next
/// turn, not before those calls return. It is prepared for the block size of the buffer, which
/// is what it will be asked for. Output channels past the ones buffered are silent.
///
/// The [`TimeSliceThread`] must be running for anything to play, and should outlive the source;
/// without it the output is silent.
///
/// ```
/// use syrp_formats::{BufferingAudioSource, FormatsError, ReaderSource};
/// use syrp_thread::TimeSliceThread;
/// /// Streams a file with about a second of read-ahead.
/// fn stream(file: ReaderSource, disk: &TimeSliceThread) -> Result<BufferingAudioSource, FormatsError> {
///     BufferingAudioSource::new(file, disk, 48_000, 2, true)
/// }
/// ```
pub struct BufferingAudioSource {
    shared: Arc<Shared>,
    /// The generation blocks must carry, or `None` while unprepared.
    generation: Option<u32>,
    prefill: bool,
}

impl fmt::Debug for BufferingAudioSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BufferingAudioSource")
            .field("position", &self.next_read_position())
            .field("total_length", &self.total_length())
            .field("looping", &self.is_looping())
            .field("prepared", &self.generation.is_some())
            .finish_non_exhaustive()
    }
}

impl BufferingAudioSource {
    /// Buffers at least `frames_to_buffer` frames of `source`, in `channels` channels, ahead of
    /// the read position. Make it several times the audio block size: a longer block than the
    /// buffer can never be filled whole. With `prefill_on_prepare`, `prepare_to_play` waits (up
    /// to five seconds) until the first block is loaded.
    ///
    /// Allocates all sample memory, and fails with `SYRP-FORMAT-0503` when it cannot.
    ///
    /// ```
    /// use syrp_audio_basics::{AudioBuffer, sources::MemoryAudioSource};
    /// use syrp_formats::BufferingAudioSource;
    /// use syrp_thread::TimeSliceThread;
    /// let disk = TimeSliceThread::new("disk");
    /// let clip = MemoryAudioSource::new(AudioBuffer::new(2, 100)?, false);
    /// let source = BufferingAudioSource::new(clip, &disk, 4096, 2, false)?;
    /// # drop(source);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn new(
        source: impl PositionableAudioSource + 'static,
        thread: &TimeSliceThread,
        frames_to_buffer: usize,
        channels: usize,
        prefill_on_prepare: bool,
    ) -> Result<Self, FormatsError> {
        let too_large = || FormatsError::BufferTooLarge {
            channels,
            frames: frames_to_buffer,
        };
        let (block, count) = block_layout(frames_to_buffer);
        let samples = block
            .checked_mul(channels)
            .and_then(|n| n.checked_mul(count))
            .and_then(|n| zeroed(n, || AtomicU32::new(0)))
            .ok_or_else(too_large)?;
        let tags = zeroed(count, Tag::default).ok_or_else(too_large)?;
        let scratch = AudioBuffer::new(channels, block).map_err(|_| too_large())?;

        let looping = source.is_looping();
        let shared = Arc::new(Shared {
            ring: Ring {
                samples,
                tags,
                block,
                channels,
            },
            position: AtomicI64::new(limited(source.next_read_position())),
            total_length: AtomicI64::new(source.total_length()),
            loop_wanted: AtomicBool::new(looping),
            loop_answer: AtomicU8::new(loop_answer(looping, looping)),
            closed: AtomicBool::new(false),
            control: Mutex::new(Control::default()),
            changed: Condvar::new(),
        });
        let client = Client {
            source,
            scratch,
            generation: None,
            loop_applied: looping,
            shared: Arc::clone(&shared),
        };
        thread.add_client(Box::new(client), Duration::ZERO);
        Ok(Self {
            shared,
            generation: None,
            prefill: prefill_on_prepare,
        })
    }

    /// Waits until the next block, as long as `info`'s active region, is loaded. Returns `false`
    /// if that does not happen within `timeout`, if the source is not prepared, or if the block
    /// is longer than the buffer.
    ///
    /// For offline rendering, before each `get_next_audio_block`. **This blocks**: never call it
    /// on the audio thread.
    ///
    /// ```
    /// use std::time::Duration;
    /// use syrp_audio_basics::sources::{AudioSource, AudioSourceChannelInfo};
    /// use syrp_formats::BufferingAudioSource;
    /// fn render(source: &mut BufferingAudioSource, info: &mut AudioSourceChannelInfo<'_>) -> bool {
    ///     let ready = source.wait_for_next_audio_block_ready(info, Duration::from_secs(10));
    ///     source.get_next_audio_block(info);
    ///     ready
    /// }
    /// ```
    #[doc(alias = "waitForNextAudioBlockReady")]
    pub fn wait_for_next_audio_block_ready(
        &self,
        info: &AudioSourceChannelInfo<'_>,
        timeout: Duration,
    ) -> bool {
        self.wait_for(info.frames(), timeout)
    }

    fn wait_for(&self, frames: usize, timeout: Duration) -> bool {
        let ring = &self.shared.ring;
        let Some(generation) = self.generation else {
            return false;
        };
        if frames > ring.usable_frames() {
            return false;
        }
        let deadline = Instant::now().checked_add(timeout);
        let start = self.next_read_position();
        let last = start + frames.max(1) as i64 - 1;
        let blocks = ring.index_of(start)..=ring.index_of(last);
        let mut control = self.shared.lock();
        loop {
            let expect = self.shared.expected(generation);
            if blocks.clone().all(|i| ring.holds(i, expect).is_some()) {
                return true;
            }
            let left = deadline.map(|d| d.saturating_duration_since(Instant::now()));
            if control.gone || left.is_some_and(|l| l.is_zero()) {
                return false;
            }
            let changed = &self.shared.changed;
            control = match left {
                None => changed
                    .wait(control)
                    .unwrap_or_else(PoisonError::into_inner),
                Some(left) => {
                    let waited = changed.wait_timeout(control, left);
                    waited.unwrap_or_else(PoisonError::into_inner).0
                }
            };
        }
    }

    /// Asks the background thread to prepare or release the source, and starts a generation, so
    /// that nothing loaded before counts any more.
    fn request(&mut self, prepare: Option<f64>) {
        let mut control = self.shared.lock();
        control.generation = control.generation.wrapping_add(1) & (u32::MAX >> 1);
        control.request = Some(prepare);
        self.generation = prepare.map(|_| control.generation);
    }
}

impl Drop for BufferingAudioSource {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Release);
    }
}

impl AudioSource for BufferingAudioSource {
    /// Forgets what is buffered and has the background thread prepare the wrapped source and
    /// load from the read position. Waits for the first block if the source was made with
    /// `prefill_on_prepare`.
    fn prepare_to_play(&mut self, samples_per_block_expected: usize, sample_rate: f64) {
        self.request(Some(sample_rate));
        if self.prefill {
            let frames = samples_per_block_expected.min(self.shared.ring.usable_frames());
            self.wait_for(frames, PREFILL_LIMIT);
        }
    }

    /// Stops buffering and has the background thread release the wrapped source. The read
    /// position stays.
    fn release_resources(&mut self) {
        self.request(None);
    }

    /// Copies the next frames out of the buffer. Real-time safe. Silent, without moving the read
    /// position, while the source is not prepared.
    fn get_next_audio_block(&mut self, info: &mut AudioSourceChannelInfo<'_>) {
        let Some(generation) = self.generation else {
            info.clear_active_region();
            return;
        };
        let (ring, start) = (&self.shared.ring, self.next_read_position());
        let expect = self.shared.expected(generation);
        let frames = info.frames();
        let mut done = 0;
        while done < frames {
            let at = start + done as i64;
            let offset = at.rem_euclid(ring.block as i64) as usize;
            let run = (frames - done).min(ring.block - offset);
            let mut part = info.slice(done..done + run);
            if !ring.copy(ring.index_of(at), offset, expect, &mut part) {
                part.clear_active_region();
            }
            done += run;
        }
        let mut end = start.saturating_add(frames as i64);
        if !self.is_looping() {
            // As the wrapped sources do: playing stops at the end, and a position already past
            // it stays.
            end = end.min(self.total_length().max(start));
        }
        self.set_next_read_position(end);
    }
}

impl PositionableAudioSource for BufferingAudioSource {
    /// Jumps to `position` and has the buffer filled from there. Real-time safe. Positions
    /// further than 2^62 frames from the start are brought within that.
    fn set_next_read_position(&mut self, position: i64) {
        let position = limited(position);
        self.shared.position.store(position, Ordering::Relaxed);
    }

    fn next_read_position(&self) -> i64 {
        self.shared.position.load(Ordering::Relaxed)
    }

    /// The wrapped source's length, as it was when a block was last loaded.
    fn total_length(&self) -> i64 {
        self.shared.total_length.load(Ordering::Relaxed)
    }

    /// The loop mode last asked for, or the wrapped source's own once the background thread has
    /// passed that on (a source that cannot loop stays `false`).
    fn is_looping(&self) -> bool {
        let wanted = self.shared.loop_wanted.load(Ordering::Relaxed);
        let answer = self.shared.loop_answer.load(Ordering::Relaxed);
        // An answer to an older request says nothing about this one.
        let refused = answer == loop_answer(wanted, !wanted);
        wanted != refused
    }

    /// Passes the loop mode on through the background thread. Real-time safe. Blocks that
    /// reach past an end of the source are loaded again, so a change made less than a few
    /// milliseconds before the end can be heard as a short silence.
    fn set_looping(&mut self, should_loop: bool) {
        let length = self.total_length();
        if self.is_looping() && !should_loop && length > 0 {
            self.set_next_read_position(self.next_read_position().rem_euclid(length));
        }
        self.shared
            .loop_wanted
            .store(should_loop, Ordering::Relaxed);
    }
}

/// The loop mode asked for and the one the source then had, in one value, so that the owner can
/// tell which request an answer belongs to.
fn loop_answer(asked: bool, looping: bool) -> u8 {
    u8::from(asked) | u8::from(looping) << 1
}

fn limited(position: i64) -> i64 {
    position.clamp(-FURTHEST, FURTHEST)
}

/// A slice of `n` values, or `None` when there is no memory for it.
fn zeroed<T>(n: usize, zero: impl FnMut() -> T) -> Option<Box<[T]>> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).ok()?;
    v.resize_with(n, zero);
    Some(v.into_boxed_slice())
}

struct Shared {
    ring: Ring,
    /// The next frame to play. Written by the owner, read by the client.
    position: AtomicI64,
    total_length: AtomicI64,
    loop_wanted: AtomicBool,
    /// [`loop_answer`]: what came of the last loop mode the client passed on.
    loop_answer: AtomicU8,
    closed: AtomicBool,
    /// Never touched by the audio thread's calls.
    control: Mutex<Control>,
    /// Signalled when a block is loaded and when the client goes away.
    changed: Condvar,
}

#[derive(Default)]
struct Control {
    /// Prepare at this sample rate, or release (`Some(None)`). Only the latest matters.
    request: Option<Option<f64>>,
    /// Goes up with every request; 31 bits, to share a word with the loop mode in a tag.
    generation: u32,
    /// The client was dropped, so nothing more will load.
    gone: bool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Control> {
        self.control.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The blocks the ring should hold: as many as fit, from the read position on.
    fn window(&self) -> Range<i64> {
        let first = self.ring.index_of(self.position.load(Ordering::Relaxed));
        first..first + self.ring.tags.len() as i64
    }

    fn expected(&self, generation: u32) -> Expected {
        Expected {
            generation,
            looping: self.loop_wanted.load(Ordering::Relaxed),
            total_length: self.total_length.load(Ordering::Relaxed),
        }
    }
}

/// What a loaded block must match to be playable.
#[derive(Clone, Copy)]
struct Expected {
    generation: u32,
    looping: bool,
    total_length: i64,
}

impl Expected {
    /// `generation` in the high 31 bits, the loop mode in the lowest.
    fn mode(self) -> u32 {
        (self.generation << 1) | u32::from(self.looping)
    }
}

/// Blocks of samples shared between the client, which writes them, and the audio thread. Block
/// `i` of the stream (frames from `i * block`) has slot `i mod tags.len()`.
///
/// Each slot is a sequence lock over atomics: the client makes `sequence` odd, writes, and makes
/// it even again; a reader that sees the same even number before and after its copy has a whole
/// block. The client never waits for the reader, nor the reader for the client.
struct Ring {
    /// `f32` bits, by slot, then channel, then frame.
    samples: Box<[AtomicU32]>,
    tags: Box<[Tag]>,
    block: usize,
    channels: usize,
}

#[derive(Default)]
struct Tag {
    /// 0 when never written, odd while being written.
    sequence: AtomicU32,
    index: AtomicI64,
    /// [`Expected::mode`] at the time of loading.
    mode: AtomicU32,
}

impl Ring {
    /// How many frames are certain to fit, wherever they start in a block.
    fn usable_frames(&self) -> usize {
        self.block * (self.tags.len() - 1)
    }

    fn index_of(&self, position: i64) -> i64 {
        position.div_euclid(self.block as i64)
    }

    fn slot(&self, index: i64) -> usize {
        index.rem_euclid(self.tags.len() as i64) as usize
    }

    /// The samples of channel `ch` in `slot`.
    fn channel(&self, slot: usize, ch: usize) -> &[AtomicU32] {
        let start = (slot * self.channels + ch) * self.block;
        &self.samples[start..start + self.block]
    }

    /// The sequence number of block `index`'s slot if it holds that block in a playable form.
    fn holds(&self, index: i64, expect: Expected) -> Option<u32> {
        let tag = &self.tags[self.slot(index)];
        let sequence = tag.sequence.load(Ordering::Acquire);
        let mode = tag.mode.load(Ordering::Relaxed);
        let block = self.block as i64;
        // A block that lies inside the source is the same in and out of a loop.
        let inside = index >= 0 && (index + 1) * block <= expect.total_length;
        let same_mode = mode == expect.mode() || (inside && mode >> 1 == expect.generation);
        let complete = sequence != 0 && sequence.is_multiple_of(2);
        (complete && same_mode && tag.index.load(Ordering::Relaxed) == index).then_some(sequence)
    }

    /// Fills `out` with block `index` from frame `offset` on. Returns `false`, with `out` in any
    /// state, if the block is not there or is replaced meanwhile.
    fn copy(
        &self,
        index: i64,
        offset: usize,
        expect: Expected,
        out: &mut AudioSourceChannelInfo<'_>,
    ) -> bool {
        let Some(sequence) = self.holds(index, expect) else {
            return false;
        };
        let slot = self.slot(index);
        for ch in 0..out.channels() {
            let out = out.channel_mut(ch);
            if ch < self.channels {
                let from = &self.channel(slot, ch)[offset..];
                for (x, bits) in out.iter_mut().zip(from) {
                    *x = f32::from_bits(bits.load(Ordering::Relaxed));
                }
            } else {
                out.fill(0.0);
            }
        }
        // Orders the loads above before the one below. If any of them saw a newer write, this
        // load sees that the sequence moved on.
        fence(Ordering::Acquire);
        self.tags[slot].sequence.load(Ordering::Relaxed) == sequence
    }

    /// Replaces the slot of block `index`. Only the client calls this.
    fn store(&self, index: i64, mode: u32, from: &AudioBuffer<f32>) {
        let slot = self.slot(index);
        let tag = &self.tags[slot];
        let sequence = tag.sequence.load(Ordering::Relaxed);
        tag.sequence
            .store(sequence.wrapping_add(1), Ordering::Relaxed);
        // Orders the odd number before the writes below.
        fence(Ordering::Release);
        tag.index.store(index, Ordering::Relaxed);
        tag.mode.store(mode, Ordering::Relaxed);
        for ch in 0..self.channels {
            for (bits, x) in self.channel(slot, ch).iter().zip(from.channel(ch)) {
                bits.store(x.to_bits(), Ordering::Relaxed);
            }
        }
        let next = match sequence.wrapping_add(2) {
            0 => 2, // 0 means never written
            n => n,
        };
        tag.sequence.store(next, Ordering::Release);
    }
}

/// The background half: owns the wrapped source and loads one block per slice.
struct Client<S> {
    source: S,
    scratch: AudioBuffer<f32>,
    /// Of the last prepare; `None` while released.
    generation: Option<u32>,
    loop_applied: bool,
    shared: Arc<Shared>,
}

impl<S: PositionableAudioSource> Client<S> {
    fn apply_request(&mut self) {
        let (request, generation) = {
            let mut control = self.shared.lock();
            (control.request.take(), control.generation)
        };
        match request {
            Some(Some(rate)) => {
                self.source.prepare_to_play(self.shared.ring.block, rate);
                self.generation = Some(generation);
            }
            Some(None) => {
                self.source.release_resources();
                self.generation = None;
            }
            None => {}
        }
    }

    fn apply_loop_mode(&mut self) {
        let wanted = self.shared.loop_wanted.load(Ordering::Relaxed);
        if wanted != self.loop_applied {
            self.source.set_looping(wanted);
            self.loop_applied = wanted;
            let answer = loop_answer(wanted, self.source.is_looping());
            self.shared.loop_answer.store(answer, Ordering::Relaxed);
        }
    }
}

impl<S: PositionableAudioSource> TimeSliceClient for Client<S> {
    fn use_time_slice(&mut self) -> Slice {
        if self.shared.closed.load(Ordering::Acquire) {
            return Slice::Done;
        }
        self.apply_request();
        self.apply_loop_mode();
        let Some(generation) = self.generation else {
            return Slice::After(IDLE);
        };
        let ring = &self.shared.ring;
        let expect = Expected {
            looping: self.loop_applied,
            ..self.shared.expected(generation)
        };
        let Some(index) = self
            .shared
            .window()
            .find(|&i| ring.holds(i, expect).is_none())
        else {
            return Slice::After(IDLE);
        };

        let start = index * ring.block as i64;
        if self.source.next_read_position() != start {
            self.source.set_next_read_position(start);
        }
        let mut info = AudioSourceChannelInfo::whole(self.scratch.as_block_mut());
        self.source.get_next_audio_block(&mut info);
        let length = self.source.total_length();
        self.shared.total_length.store(length, Ordering::Relaxed);

        // The owner may have moved or changed the loop mode while the block was read. Then the
        // slot may hold what it needs now, and `wait_for` may have promised that. `wait_for`
        // checks under the same lock, so this either sees the owner's change or is seen by it.
        // The lock also keeps a waiter from missing the block between its check and its wait.
        let control = self.shared.lock();
        let same_mode = self.shared.loop_wanted.load(Ordering::Relaxed) == self.loop_applied;
        if same_mode && self.shared.window().contains(&index) {
            ring.store(index, expect.mode(), &self.scratch);
        }
        drop(control);
        self.shared.changed.notify_all();
        Slice::Again
    }
}

impl<S> Drop for Client<S> {
    fn drop(&mut self) {
        self.shared.lock().gone = true;
        self.shared.changed.notify_all();
    }
}
