// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`BufferingReader`].

use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use syrp_audio_basics::AudioBuffer;
use syrp_format_api::{AnyBlockMut, AudioReader, AudioSpec, FormatError, Metadata};
use syrp_thread::{Slice, TimeSliceClient, TimeSliceThread};

use crate::FormatsError;

/// How long the background client sleeps when everything it should hold is loaded. A read
/// cannot wake it (the thread is only borrowed at construction), so this bounds how late it
/// notices a jump.
pub(crate) const IDLE: Duration = Duration::from_millis(5);

/// Splits a request to buffer `frames` frames into `(frames per block, blocks)`. One block more
/// than the request needs is kept, so that many frames fit wherever they start in a block.
pub(crate) fn block_layout(frames: usize) -> (usize, usize) {
    let block = (frames / 8).clamp(256, 16_384);
    (block, frames.div_ceil(block) + 1)
}

/// A reader that reads another one ahead of time on a background thread, so that reading in
/// order rarely waits for the disk or the decoder.
///
/// The background thread keeps the blocks from the last read position onwards loaded. A
/// [`read`](AudioReader::read) copies what is loaded and waits up to the
/// [read timeout](Self::set_read_timeout) for the rest. What is still missing then reads as
/// silence, the read returns `Ok`, and [`timed_out_reads`](Self::timed_out_reads) goes up by
/// one. That count is Syrp's form of the `false` JUCE returns. Asking for the same frames again
/// a little later finds them, as long as the request is no longer than the buffer.
///
/// If the wrapped reader fails, the first read that needs the failed frames returns its error;
/// a later read tries again. All sample memory is allocated by [`new`](Self::new).
///
/// The [`TimeSliceThread`] must be running for anything to load, and should outlive the reader:
/// once it is dropped, reads no longer wait and frames that are not loaded are silent.
/// Dropping the reader does not wait for the thread, which drops the wrapped reader on its next
/// turn. A read takes a lock and may wait, so it does not belong on the audio thread.
///
/// ```
/// use std::time::Duration;
/// use syrp_format_api::AudioReader;
/// use syrp_formats::{BufferingReader, FormatsError};
/// use syrp_thread::TimeSliceThread;
/// fn streamed(
///     file: Box<dyn AudioReader>,
///     disk: &TimeSliceThread,
/// ) -> Result<BufferingReader, FormatsError> {
///     let mut reader = BufferingReader::new(file, disk, 48_000)?;
///     reader.set_read_timeout(Duration::from_millis(100));
///     Ok(reader)
/// }
/// ```
#[doc(alias = "BufferingAudioReader")]
pub struct BufferingReader {
    shared: Arc<Shared>,
    spec: AudioSpec,
    metadata: Metadata,
    length: u64,
    timeout: Duration,
    timed_out: u64,
}

impl fmt::Debug for BufferingReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BufferingReader")
            .field("length", &self.length)
            .field("frames_per_block", &self.shared.block)
            .field("timeout", &self.timeout)
            .field("timed_out_reads", &self.timed_out)
            .finish_non_exhaustive()
    }
}

impl BufferingReader {
    /// Wraps `reader` and starts loading its first frames on `thread`. At least
    /// `frames_to_buffer` frames, or the whole file if it is shorter, are kept ahead of the
    /// read position. The read timeout starts at zero.
    ///
    /// Fails with `SYRP-FORMAT-0503` when the buffer cannot be allocated.
    ///
    /// ```
    /// use syrp_format_api::AudioReader;
    /// use syrp_formats::{BufferingReader, FormatsError};
    /// use syrp_thread::{Priority, TimeSliceThread};
    /// fn wrap(file: Box<dyn AudioReader>) -> Result<(), Box<dyn std::error::Error>> {
    ///     let disk = TimeSliceThread::new("disk");
    ///     disk.start(Priority::Normal)?;
    ///     let _reader = BufferingReader::new(file, &disk, 32_768)?;
    ///     Ok(())
    /// }
    /// ```
    pub fn new(
        reader: Box<dyn AudioReader>,
        thread: &TimeSliceThread,
        frames_to_buffer: usize,
    ) -> Result<Self, FormatsError> {
        let (spec, metadata) = (*reader.spec(), reader.metadata().clone());
        let length = reader.length();
        let channels = spec.channel_count();
        let too_large = || FormatsError::BufferTooLarge {
            channels,
            frames: frames_to_buffer,
        };

        let useful = usize::try_from(length).unwrap_or(usize::MAX);
        let (block, count) = block_layout(frames_to_buffer.min(useful));
        let mut slots = Vec::new();
        slots.try_reserve_exact(count).map_err(|_| too_large())?;
        for _ in 0..count {
            let samples = Samples::new(&spec, block).ok_or_else(too_large)?;
            slots.push(Slot {
                holds: None,
                samples: Some(samples),
                error: None,
            });
        }

        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                slots,
                position: 0,
                closed: false,
                abandoned: false,
            }),
            loaded: Condvar::new(),
            block,
        });
        let client = Client {
            reader,
            length,
            shared: Arc::clone(&shared),
        };
        thread.add_client(Box::new(client), Duration::ZERO);
        Ok(Self {
            shared,
            spec,
            metadata,
            length,
            timeout: Duration::ZERO,
            timed_out: 0,
        })
    }

    /// Sets how long one read may wait in total for frames that are not loaded yet. Zero, the
    /// default, never waits. [`Duration::MAX`] waits until the frames arrive, which JUCE asks
    /// for with a negative number; use it only while the background thread is running.
    ///
    /// ```
    /// use std::time::Duration;
    /// use syrp_formats::BufferingReader;
    /// fn for_offline_rendering(r: &mut BufferingReader) { r.set_read_timeout(Duration::MAX) }
    /// ```
    #[doc(alias = "setReadTimeout")]
    pub fn set_read_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    /// How many reads returned silence for frames that were not loaded in time.
    ///
    /// ```
    /// use syrp_formats::BufferingReader;
    /// fn kept_up(r: &BufferingReader) -> bool { r.timed_out_reads() == 0 }
    /// ```
    #[must_use]
    pub fn timed_out_reads(&self) -> u64 {
        self.timed_out
    }
}

impl Drop for BufferingReader {
    fn drop(&mut self) {
        self.shared.lock().closed = true;
    }
}

impl AudioReader for BufferingReader {
    fn spec(&self) -> &AudioSpec {
        &self.spec
    }

    fn length(&self) -> u64 {
        self.length
    }

    fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    fn read_samples(&mut self, mut dest: AnyBlockMut<'_>, start: u64) -> Result<(), FormatError> {
        // `None` (a deadline past the end of time) means no limit.
        let deadline = Instant::now().checked_add(self.timeout);
        let block = self.shared.block as u64;
        // `read` stays inside the file, but a direct caller may not. Blocks past the end never
        // load, so waiting for one could last forever.
        let inside = usize::try_from(self.length.saturating_sub(start)).unwrap_or(usize::MAX);
        let frames = dest.frames().min(inside);
        dest.slice_frames_mut(frames..dest.frames()).clear();
        let mut first_missing = None;
        let mut st = self.shared.lock();
        st.position = start;
        let mut done = 0;
        while done < frames {
            let at = start + done as u64;
            // Lossless: the remainder is below `block`, which is a `usize`.
            let (index, offset) = (at / block, (at % block) as usize);
            let run = (frames - done).min(self.shared.block - offset);
            if first_missing.is_none() {
                st.position = at;
            }
            let slot;
            (st, slot) = self.shared.wait_for(st, index, deadline);
            let mut part = dest.slice_frames_mut(done..done + run);
            match slot {
                Some(slot) => {
                    let slot = &mut st.slots[slot];
                    if let Some(error) = slot.error.take() {
                        slot.holds = None;
                        return Err(error);
                    }
                    if let Some(samples) = &slot.samples {
                        samples.copy_to(&mut part, offset)?;
                    }
                }
                None => {
                    part.clear();
                    first_missing.get_or_insert(at);
                }
            }
            done += run;
        }
        // Load what was missing, for a caller that asks again; else what comes next.
        st.position = first_missing.unwrap_or(start + frames as u64);
        drop(st);
        self.timed_out += u64::from(first_missing.is_some());
        Ok(())
    }
}

struct Shared {
    state: Mutex<State>,
    /// Signalled when a block arrives and when the client goes away.
    loaded: Condvar,
    /// Frames per block.
    block: usize,
}

struct State {
    /// Block `i` of the file (frames from `i * block`) lives in slot `i % slots.len()`.
    slots: Vec<Slot>,
    /// The frame to load from: `slots.len()` blocks starting with the one that holds it.
    position: u64,
    /// The reader was dropped.
    closed: bool,
    /// The client was dropped, so nothing more will load.
    abandoned: bool,
}

struct Slot {
    /// The block of the file this slot has the samples, or the error, of.
    holds: Option<u64>,
    /// `None` while the client fills them outside the lock.
    samples: Option<Samples>,
    error: Option<FormatError>,
}

impl State {
    fn slot_of(&self, index: u64) -> usize {
        (index % self.slots.len() as u64) as usize
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until block `index` is in its slot, and returns that slot. `None` when the
    /// deadline passes or the client is gone first.
    fn wait_for<'a>(
        &self,
        mut st: MutexGuard<'a, State>,
        index: u64,
        deadline: Option<Instant>,
    ) -> (MutexGuard<'a, State>, Option<usize>) {
        let slot = st.slot_of(index);
        loop {
            if st.slots[slot].holds == Some(index) {
                return (st, Some(slot));
            }
            if st.abandoned {
                return (st, None);
            }
            st = match deadline.map(|d| d.saturating_duration_since(Instant::now())) {
                None => self.loaded.wait(st).unwrap_or_else(PoisonError::into_inner),
                Some(left) if left.is_zero() => return (st, None),
                Some(left) => {
                    let waited = self.loaded.wait_timeout(st, left);
                    waited.unwrap_or_else(PoisonError::into_inner).0
                }
            };
        }
    }
}

/// The background half: owns the wrapped reader and loads one block per slice.
struct Client {
    reader: Box<dyn AudioReader>,
    length: u64,
    shared: Arc<Shared>,
}

impl TimeSliceClient for Client {
    fn use_time_slice(&mut self) -> Slice {
        let block = self.shared.block as u64;
        let mut st = self.shared.lock();
        if st.closed {
            return Slice::Done;
        }
        let first = st.position / block;
        let blocks = self.length.div_ceil(block);
        let wanted = first..blocks.min(first + st.slots.len() as u64);
        let next = wanted
            .map(|i| (i, st.slot_of(i)))
            .find(|&(i, slot)| st.slots[slot].holds != Some(i));
        let Some((index, slot)) = next else {
            return Slice::After(IDLE);
        };
        st.slots[slot].holds = None;
        st.slots[slot].error = None;
        let Some(mut samples) = st.slots[slot].samples.take() else {
            return Slice::Done; // Only this client takes samples, and it always returns them.
        };
        drop(st);

        let start = index * block;
        let frames = (self.length - start).min(block) as usize;
        let result = self
            .reader
            .read_samples(samples.first_frames(frames), start);

        let mut st = self.shared.lock();
        st.slots[slot].samples = Some(samples);
        st.slots[slot].holds = Some(index);
        st.slots[slot].error = result.err();
        self.shared.loaded.notify_all();
        Slice::Again
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.shared.lock().abandoned = true;
        self.shared.loaded.notify_all();
    }
}

/// One block of samples, in a type that holds the source's bit depth without loss.
enum Samples {
    F32(AudioBuffer<f32>),
    F64(AudioBuffer<f64>),
}

impl Samples {
    fn new(spec: &AudioSpec, frames: usize) -> Option<Self> {
        let channels = spec.channel_count();
        // `f32` holds integers of up to 25 bits with their sign, and 32-bit floats.
        let single = spec.bits_per_sample() <= if spec.is_float() { 32 } else { 25 };
        if single {
            AudioBuffer::new(channels, frames).ok().map(Self::F32)
        } else {
            AudioBuffer::new(channels, frames).ok().map(Self::F64)
        }
    }

    fn first_frames(&mut self, frames: usize) -> AnyBlockMut<'_> {
        match self {
            Self::F32(b) => AnyBlockMut::F32(b.as_block_mut().into_slice_frames(0..frames)),
            Self::F64(b) => AnyBlockMut::F64(b.as_block_mut().into_slice_frames(0..frames)),
        }
    }

    /// Fills `dest` with the frames from `offset` on.
    fn copy_to(&self, dest: &mut AnyBlockMut<'_>, offset: usize) -> Result<(), FormatError> {
        let range = offset..offset + dest.frames();
        for ch in 0..dest.channels() {
            match (self, &mut *dest) {
                (Self::F32(from), AnyBlockMut::F32(to)) => {
                    to.channel_mut(ch)
                        .copy_from_slice(&from.channel(ch)[range.clone()]);
                }
                (Self::F64(from), AnyBlockMut::F64(to)) => {
                    to.channel_mut(ch)
                        .copy_from_slice(&from.channel(ch)[range.clone()]);
                }
                (Self::F32(from), AnyBlockMut::F64(to)) => {
                    let from = &from.channel(ch)[range.clone()];
                    for (t, &f) in to.channel_mut(ch).iter_mut().zip(from) {
                        *t = f64::from(f);
                    }
                }
                (Self::F64(from), AnyBlockMut::F32(to)) => {
                    let from = &from.channel(ch)[range.clone()];
                    for (t, &f) in to.channel_mut(ch).iter_mut().zip(from) {
                        *t = f as f32;
                    }
                }
                _ => return Err(FormatError::unsupported("this block's sample type")),
            }
        }
        Ok(())
    }
}
