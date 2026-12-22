// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`MidiMessageCollector`]: from MIDI messages with times to blocks with sample offsets.
//!
//! Messages cross to the audio thread as [`Chunk`]s in a queue, so that neither side touches the
//! heap for them. `Shared` counts chunks: `sent` moves only when a whole message is in the
//! queue, and `taken` tells the sender how much room there is.

use std::fmt;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use syrp_device_api::MidiInputCallback;
use syrp_midi::{MidiBuffer, MidiData, MidiMessage};
use syrp_rt::spsc;

/// Room for this many short messages, or 16 bytes of SysEx for each.
const DEFAULT_CAPACITY: usize = 4096;
const CHUNK_BYTES: usize = 16;

/// A message that seems to be older than this on arrival, in seconds, was timed by another
/// clock than those before it.
const LONGEST_DELAY: f64 = 0.25;
/// How far two clocks may drift apart, in seconds per second.
const DRIFT: f64 = 0.001;

/// A piece of a message.
#[derive(Clone, Copy)]
struct Chunk {
    /// When the message happened, on the collector's clock.
    time: f64,
    /// How many bytes of the message are in this chunk and those after it.
    left: usize,
    bytes: [u8; CHUNK_BYTES],
}

type Clock = Arc<dyn Fn() -> f64 + Send + Sync>;

struct Shared {
    clock: Clock,
    /// Chunks of complete messages ever put into the queue.
    sent: AtomicUsize,
    /// Chunks ever taken out.
    taken: AtomicUsize,
    dropped: AtomicU64,
}

struct Sender {
    queue: spsc::Producer<Chunk>,
    timeline: Timeline,
}

/// Collects MIDI messages from any threads for the audio thread, which takes them out block by
/// block through the [`MidiCollectorReader`] that [`new`](Self::new) returns with it.
///
/// It is a [`MidiInputCallback`], so it can be registered with
/// [`add_midi_input_device_callback`](crate::AudioDeviceManager::add_midi_input_device_callback).
/// Clones feed the same reader. Adding messages takes a lock, so do not do it on the audio
/// thread.
///
/// # Timing
/// A message's timestamp only counts relative to those of the messages before it, because every
/// MIDI backend has a clock of its own. The collector lines that clock up with its own by
/// taking the message that arrived with the least delay as on time. Messages that share no clock
/// with the others, such as those without a timestamp, count from when they are added.
///
/// ```
/// use syrp_devices::MidiMessageCollector;
/// use syrp_midi::{MidiBuffer, MidiMessage};
/// let (collector, mut reader) = MidiMessageCollector::new();
/// reader.reset(48_000.0); // in the audio callback's `about_to_start`
/// collector.add_message_to_queue(&MidiMessage::note_on(1, 60, 100)?);
///
/// let mut block = MidiBuffer::with_capacity(256, 4096);
/// reader.remove_next_block_of_messages(&mut block, 512); // on the audio thread
/// assert_eq!(block.len(), 1);
/// # Ok::<(), syrp_midi::MidiError>(())
/// ```
#[derive(Clone)]
pub struct MidiMessageCollector {
    shared: Arc<Shared>,
    sender: Arc<Mutex<Sender>>,
}

impl MidiMessageCollector {
    /// A collector with room for 4,096 short messages, and its reader.
    /// ```
    /// let (collector, reader) = syrp_devices::MidiMessageCollector::new();
    /// assert_eq!(collector.dropped_messages(), 0);
    /// ```
    #[must_use]
    pub fn new() -> (MidiMessageCollector, MidiCollectorReader) {
        Self::with_capacity(DEFAULT_CAPACITY)
    }

    /// A collector with room for `messages` messages, and its reader. A message longer than 16
    /// bytes takes the room of one per 16 bytes.
    ///
    /// # Panics
    /// If there is no memory for it.
    /// ```
    /// use syrp_devices::MidiMessageCollector;
    /// use syrp_midi::MidiMessage;
    /// let (collector, _reader) = MidiMessageCollector::with_capacity(1);
    /// let note = MidiMessage::note_on(1, 60, 100)?;
    /// assert!(collector.add_message_to_queue(&note));
    /// assert!(!collector.add_message_to_queue(&note)); // full
    /// # Ok::<(), syrp_midi::MidiError>(())
    /// ```
    #[doc(alias = "ensureStorageAllocated")]
    #[must_use]
    pub fn with_capacity(messages: usize) -> (MidiMessageCollector, MidiCollectorReader) {
        let start = Instant::now();
        Self::with_clock(messages, move || start.elapsed().as_secs_f64())
    }

    /// As [`with_capacity`](Self::with_capacity), with a clock that returns the time in seconds,
    /// for rendering offline and for tests. The clock must never go back, and it is called on
    /// the audio thread, so it must not block or allocate.
    /// ```
    /// use syrp_devices::MidiMessageCollector;
    /// let (_collector, _reader) = MidiMessageCollector::with_clock(256, || 0.0);
    /// ```
    #[must_use]
    pub fn with_clock(
        messages: usize,
        clock: impl Fn() -> f64 + Send + Sync + 'static,
    ) -> (MidiMessageCollector, MidiCollectorReader) {
        let (producer, consumer) = spsc::channel(messages);
        let shared = Arc::new(Shared {
            clock: Arc::new(clock),
            sent: AtomicUsize::new(0),
            taken: AtomicUsize::new(0),
            dropped: AtomicU64::new(0),
        });
        let sender = Sender {
            queue: producer,
            timeline: Timeline::default(),
        };
        let collector = MidiMessageCollector {
            shared: Arc::clone(&shared),
            sender: Arc::new(Mutex::new(sender)),
        };
        let reader = MidiCollectorReader {
            shared,
            queue: consumer,
            message: Vec::with_capacity(messages.saturating_mul(CHUNK_BYTES)),
            sample_rate: 44_100.0,
            last_block: f64::NEG_INFINITY,
        };
        (collector, reader)
    }

    /// Adds a message for the next block and returns whether there was room. If not, the message
    /// is dropped, and those already waiting stay. Any thread but the audio thread.
    ///
    /// A message without bytes has nothing to deliver: it returns `true` and never arrives.
    ///
    /// ```
    /// use syrp_midi::MidiMessage;
    /// let (collector, _reader) = syrp_devices::MidiMessageCollector::new();
    /// assert!(collector.add_message_to_queue(&MidiMessage::controller(1, 7, 100)?));
    /// # Ok::<(), syrp_midi::MidiError>(())
    /// ```
    #[doc(alias = "addMessageToQueue")]
    pub fn add_message_to_queue(&self, message: &MidiMessage) -> bool {
        let shared = &*self.shared;
        // Nothing under the lock can leave it inconsistent, except a clock that panics.
        let mut sender = self.sender.lock().unwrap_or_else(PoisonError::into_inner);
        let time = sender.timeline.place(message.timestamp(), (shared.clock)());
        let bytes = message.bytes();
        let chunks = bytes.len().div_ceil(CHUNK_BYTES);
        let sent = shared.sent.load(Ordering::Relaxed); // only changed under the lock
        let waiting = sent.wrapping_sub(shared.taken.load(Ordering::Acquire));
        if chunks > sender.queue.capacity() - waiting {
            shared.dropped.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        for (i, part) in bytes.chunks(CHUNK_BYTES).enumerate() {
            let mut chunk = Chunk {
                time,
                left: bytes.len() - i * CHUNK_BYTES,
                bytes: [0; CHUNK_BYTES],
            };
            chunk.bytes[..part.len()].copy_from_slice(part);
            let pushed = sender.queue.try_push(chunk);
            debug_assert!(pushed.is_ok(), "there was room for the whole message");
        }
        shared
            .sent
            .store(sent.wrapping_add(chunks), Ordering::Release);
        true
    }

    /// How many messages have been lost because the queue, or the buffer given to the reader,
    /// was full.
    /// ```
    /// assert_eq!(syrp_devices::MidiMessageCollector::new().0.dropped_messages(), 0);
    /// ```
    #[must_use]
    pub fn dropped_messages(&self) -> u64 {
        self.shared.dropped.load(Ordering::Relaxed)
    }
}

impl MidiInputCallback for MidiMessageCollector {
    fn message(&mut self, message: &MidiMessage) {
        self.add_message_to_queue(message);
    }
}

impl fmt::Debug for MidiMessageCollector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MidiMessageCollector")
            .field("dropped_messages", &self.dropped_messages())
            .finish_non_exhaustive()
    }
}

/// Puts the timestamps of an unknown clock on the collector's.
#[derive(Default)]
struct Timeline {
    /// The collector's time minus the message's, for the least delayed message so far, and when
    /// the last message arrived.
    offset: Option<(f64, f64)>,
}

impl Timeline {
    /// When a message with `timestamp` that arrives at `now` happened. Never after `now`.
    fn place(&mut self, timestamp: f64, now: f64) -> f64 {
        let mut offset = now - timestamp;
        if let Some((least, last)) = self.offset {
            // Letting the offset grow follows a clock that runs slower than ours.
            let least = least + (now - last) * DRIFT;
            if offset - least <= LONGEST_DELAY {
                offset = offset.min(least);
            }
        }
        if !offset.is_finite() {
            return now;
        }
        self.offset = Some((offset, now));
        timestamp + offset
    }
}

/// The audio thread's side of a [`MidiMessageCollector`].
///
/// It never locks, allocates or frees. Drop it off the audio thread.
/// ```
/// use syrp_devices::MidiMessageCollector;
/// let (_collector, mut reader) = MidiMessageCollector::new();
/// reader.reset(44_100.0);
/// ```
pub struct MidiCollectorReader {
    shared: Arc<Shared>,
    queue: spsc::Consumer<Chunk>,
    /// The message being put together. Has room for as much as the queue.
    message: Vec<u8>,
    sample_rate: f64,
    /// When the last block was taken.
    last_block: f64,
}

impl MidiCollectorReader {
    /// Forgets all waiting messages and sets the sample rate of the blocks to come. Call it
    /// before the first block; without it, the rate is 44.1 kHz. RT-safe.
    ///
    /// # Panics
    /// If `sample_rate` is not above 0 and finite. A panic on the audio thread is fatal to the
    /// stream, so check a rate that does not come from an open device before it gets there.
    /// ```
    /// use syrp_midi::{MidiBuffer, MidiMessage};
    /// let (collector, mut reader) = syrp_devices::MidiMessageCollector::new();
    /// collector.add_message_to_queue(&MidiMessage::note_on(1, 60, 100)?);
    /// reader.reset(48_000.0);
    /// let mut block = MidiBuffer::with_capacity(16, 64);
    /// reader.remove_next_block_of_messages(&mut block, 512);
    /// assert!(block.is_empty());
    /// # Ok::<(), syrp_midi::MidiError>(())
    /// ```
    pub fn reset(&mut self, sample_rate: f64) {
        assert!(
            sample_rate > 0.0 && sample_rate.is_finite(),
            "a sample rate must be above 0 and finite"
        );
        self.sample_rate = sample_rate;
        self.last_block = f64::NEG_INFINITY;
        let mut waiting = self.waiting();
        while self.next_message(&mut waiting).is_some() {}
    }

    /// Moves every waiting message to `block`, at an offset from 0 to `frames - 1`. Call it once
    /// per block on the audio thread, and make `block` large enough beforehand: a message that
    /// does not fit is dropped. What `block` holds already stays. Does nothing if `frames` is 0.
    ///
    /// The block covers the `frames` frames of time up to now, so a message is heard one block
    /// after it happened, and the distance between two messages is kept. A message from before
    /// that is late and gets offset 0. If more time than that has passed since the last call,
    /// the block covers all of it from the first waiting message on, compressed.
    /// ```
    /// use syrp_midi::MidiBuffer;
    /// let (_collector, mut reader) = syrp_devices::MidiMessageCollector::new();
    /// let mut block = MidiBuffer::with_capacity(256, 4096);
    /// reader.remove_next_block_of_messages(&mut block, 512);
    /// assert!(block.is_empty());
    /// ```
    #[doc(alias = "removeNextBlockOfMessages")]
    pub fn remove_next_block_of_messages(&mut self, block: &mut MidiBuffer, frames: u32) {
        if frames == 0 {
            return;
        }
        // Counted before looking at the clock, so no message is from the future.
        let mut waiting = self.waiting();
        let now = (self.shared.clock)();
        let mut start = now - f64::from(frames) / self.sample_rate;
        let mut first = true;
        while let Some(time) = self.next_message(&mut waiting) {
            if first {
                start = start.min(time.max(self.last_block));
                first = false;
            }
            // Above 0: `start` is at least a frame before `now`. The cast saturates.
            let position = (time - start) / (now - start);
            // The small addition keeps a time that is exactly on a frame there.
            let offset = (position * f64::from(frames) + 1e-6) as u32;
            let added = block.try_add_event(&self.message, offset.min(frames - 1));
            if added.is_err() {
                self.shared.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
        self.last_block = now;
    }

    /// How many chunks of complete messages are in the queue.
    fn waiting(&self) -> usize {
        let sent = self.shared.sent.load(Ordering::Acquire);
        sent.wrapping_sub(self.shared.taken.load(Ordering::Relaxed)) // only changed here
    }

    /// Takes the next of the `waiting` chunks' messages into `self.message` and returns its
    /// time.
    fn next_message(&mut self, waiting: &mut usize) -> Option<f64> {
        self.message.clear();
        while *waiting > 0 {
            let chunk = self.queue.try_pop()?;
            *waiting -= 1;
            self.shared.taken.fetch_add(1, Ordering::Release);
            let here = chunk.left.min(CHUNK_BYTES);
            self.message.extend_from_slice(&chunk.bytes[..here]);
            if chunk.left <= CHUNK_BYTES {
                return Some(chunk.time);
            }
        }
        None
    }
}

impl fmt::Debug for MidiCollectorReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MidiCollectorReader")
            .field("sample_rate", &self.sample_rate)
            .finish_non_exhaustive()
    }
}
