//! The IO cycle: from the HAL's buffer lists to `AudioBlock`s, the callback, and back.
//!
//! [`IoGate`] is what the HAL's IO thread calls. That thread never waits: when another thread
//! has closed the gate, it plays silence and returns.

use std::cell::UnsafeCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU8, Ordering};
use std::thread;
use std::time::Duration;

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_device_api::{AudioCallback, AudioDeviceSetup, ChannelMask, DeviceRtCtx};

use crate::CoreAudioError;

/// One stream's samples: the layout of Core Audio's `AudioBuffer` (checked in `mac.rs`).
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub(crate) struct RawBuffer {
    /// Channels interleaved in `data`; 1 for a non-interleaved stream.
    pub(crate) channels: u32,
    pub(crate) bytes: u32,
    /// Null for a stream that is switched off.
    pub(crate) data: *mut f32,
}

impl RawBuffer {
    /// Frames in the buffer, whether or not it has data.
    fn frames(&self) -> usize {
        let sample = size_of::<f32>();
        (self.bytes as usize / sample)
            .checked_div(self.channels as usize)
            .unwrap_or(0)
    }

    /// Frames that can be read or written.
    fn usable_frames(&self) -> usize {
        match !self.data.is_null() && self.data.is_aligned() {
            true => self.frames(),
            false => 0,
        }
    }
}

/// Frames in this cycle, from the first stream that has channels.
fn cycle_frames(list: &[RawBuffer]) -> Option<usize> {
    list.iter().find(|b| b.channels > 0).map(RawBuffer::frames)
}

/// Every active channel in the list, in ascending order: its buffer and its place in it. The
/// mask's channel 0 is the list's channel `first`.
fn active(
    list: &[RawBuffer],
    mask: ChannelMask,
    first: u32,
) -> impl Iterator<Item = (RawBuffer, usize)> {
    let limit = ChannelMask::MAX_CHANNELS;
    let channels = list
        .iter()
        .flat_map(move |b| (0..b.channels).map(move |c| (*b, c as usize)));
    (0..limit)
        .zip(channels.skip(first as usize))
        .filter(move |(channel, _)| mask.contains(*channel))
        .map(|(_, place)| place)
}

/// Silences every buffer in the list.
///
/// # Safety
/// Each non-null, aligned `data` must be valid for writes of `bytes` bytes, unaliased.
unsafe fn silence(list: &[RawBuffer]) {
    for b in list {
        let samples = b.usable_frames() * b.channels as usize;
        if samples > 0 {
            // SAFETY: the buffer holds `samples` writable `f32`s (caller), and 0 is a float.
            unsafe { b.data.write_bytes(0, samples) };
        }
    }
}

/// One side's planar samples for the callback, one channel per active mask bit.
struct Planar {
    mask: ChannelMask,
    first: u32,
    channels: usize,
    stride: usize,
    samples: Vec<f32>,
}

impl Planar {
    fn new(mask: ChannelMask, first: u32, frames: usize) -> Result<Self, CoreAudioError> {
        let (channels, stride) = (mask.count() as usize, frames.next_multiple_of(16));
        let mut samples = Vec::new();
        let len = channels * stride;
        samples
            .try_reserve_exact(len)
            .map_err(|_| CoreAudioError::OutOfMemory)?;
        samples.resize(len, 0.0);
        Ok(Planar {
            mask,
            first,
            channels,
            stride,
            samples,
        })
    }

    /// Copies `frames` frames from `start` on out of the HAL's buffers; what they lack is 0.
    ///
    /// # Safety
    /// Each non-null, aligned `data` in `list` must be valid for reads of `bytes` bytes.
    unsafe fn gather(&mut self, list: &[RawBuffer], start: usize, frames: usize) {
        self.samples.fill(0.0);
        let rows = self.samples.chunks_exact_mut(self.stride);
        for (row, (b, offset)) in rows.zip(active(list, self.mask, self.first)) {
            let step = b.channels as usize;
            for frame in start..b.usable_frames().min(start + frames) {
                // SAFETY: `frame` is below the buffer's frame count and `offset` below its
                // channel count, so the sample lies in the readable buffer (caller).
                row[frame - start] = unsafe { b.data.add(frame * step + offset).read() };
            }
        }
    }

    /// Copies `frames` frames into the HAL's buffers from `start` on.
    ///
    /// # Safety
    /// As for [`silence`].
    unsafe fn scatter(&self, list: &[RawBuffer], start: usize, frames: usize) {
        let rows = self.samples.chunks_exact(self.stride);
        for (row, (b, offset)) in rows.zip(active(list, self.mask, self.first)) {
            let step = b.channels as usize;
            for frame in start..b.usable_frames().min(start + frames) {
                // SAFETY: as in `gather`, and the buffer is writable (caller).
                unsafe { b.data.add(frame * step + offset).write(row[frame - start]) };
            }
        }
    }
}

/// Turns the HAL's sample times into frames since the first block.
#[derive(Default)]
struct Clock {
    /// The sample time of position 0.
    origin: Option<f64>,
    /// The first position not played yet.
    next: u64,
}

impl Clock {
    /// The position of a block at `time`, which skips ahead over dropped blocks. It never goes
    /// back: a time before the end of the last block restarts the timeline there, and a block
    /// without a time follows the last one.
    fn advance(&mut self, time: Option<f64>, frames: usize) -> u64 {
        let mut position = self.next;
        if let Some(time) = time.filter(|t| t.is_finite()) {
            let here = time - self.next as f64;
            let origin = *self.origin.get_or_insert(here);
            let elapsed = (time - origin).round();
            if elapsed < self.next as f64 {
                self.origin = Some(here);
            } else {
                position = elapsed as u64;
            }
        }
        self.next = position.saturating_add(frames as u64);
        position
    }
}

/// The buffers for one run, allocated before the callback is told about it.
pub(crate) struct IoBuffers {
    input: Planar,
    output: Planar,
    frames: usize,
    rate: f64,
}

impl IoBuffers {
    /// `first_input` is the HAL's input channel that is the setup's channel 0.
    pub(crate) fn new(setup: &AudioDeviceSetup, first_input: u32) -> Result<Self, CoreAudioError> {
        let frames = setup.buffer_size() as usize;
        Ok(IoBuffers {
            input: Planar::new(setup.inputs(), first_input, frames)?,
            output: Planar::new(setup.outputs(), 0, frames)?,
            frames,
            rate: setup.sample_rate(),
        })
    }
}

struct IoCore {
    buffers: IoBuffers,
    clock: Clock,
    callback: Box<dyn AudioCallback>,
}

impl IoCore {
    /// Runs one cycle, in several blocks if the HAL brings more frames than the buffer size.
    ///
    /// # Safety
    /// As for [`IoGate::run`].
    unsafe fn run(&mut self, input: &[RawBuffer], output: &[RawBuffer], time: Option<f64>) {
        let b = &mut self.buffers;
        let total = cycle_frames(output)
            .or_else(|| cycle_frames(input))
            .unwrap_or(b.frames);
        let first = self.clock.advance(time, total);
        for start in (0..total).step_by(b.frames) {
            let frames = b.frames.min(total - start);
            // SAFETY: `input` is readable (caller).
            unsafe { b.input.gather(input, start, frames) };
            b.output.samples.fill(0.0);
            let i = AudioBlock::new(&b.input.samples, b.input.channels, frames, b.input.stride);
            let (channels, stride) = (b.output.channels, b.output.stride);
            let o = AudioBlockMut::new(&mut b.output.samples, channels, frames, stride);
            let (Ok(i), Ok(o)) = (i, o) else {
                return; // Cannot happen: the shapes are the ones the buffers were made for.
            };
            let mut rt = DeviceRtCtx::new(first + start as u64, b.rate);
            self.callback.process(i, o, &mut rt);
            // SAFETY: `output` is writable (caller).
            unsafe { b.output.scatter(output, start, frames) };
        }
    }
}

/// No thread is using the core; the next cycle may.
const READY: u8 = 0;
/// The IO thread is using the core.
const BUSY: u8 = 1;
/// The callback panicked, so it gets no more blocks.
const FAILED: u8 = 2;
/// The core has been taken out.
const CLOSED: u8 = 3;

/// Hands the callback back and forth between the IO thread and the thread that stops it.
pub(crate) struct IoGate {
    state: AtomicU8,
    core: UnsafeCell<Option<IoCore>>,
}

// SAFETY: `core` is touched only by the thread that moved `state` from READY to BUSY, or from
// READY or FAILED to CLOSED, and those moves exclude each other. The acquire on entry and the
// release on exit order the accesses, and `IoCore` is `Send`.
unsafe impl Sync for IoGate {}

impl IoGate {
    pub(crate) fn new(buffers: IoBuffers, callback: Box<dyn AudioCallback>) -> Self {
        IoGate {
            state: AtomicU8::new(READY),
            core: UnsafeCell::new(Some(IoCore {
                buffers,
                clock: Clock::default(),
                callback,
            })),
        }
    }

    /// One IO cycle: silences `output`, then runs the callback unless the gate is closed.
    /// Never allocates, locks or waits. A panic in the callback ends its run in silence.
    ///
    /// # Safety
    /// Each non-null, aligned `data` must be valid for `bytes` bytes for the whole call: for
    /// reads in `input`, and for unaliased writes in `output`.
    pub(crate) unsafe fn run(&self, input: &[RawBuffer], output: &[RawBuffer], time: Option<f64>) {
        // SAFETY: `output` is writable (caller).
        unsafe { silence(output) };
        let (enter, fail) = (Ordering::Acquire, Ordering::Relaxed);
        if self
            .state
            .compare_exchange(READY, BUSY, enter, fail)
            .is_err()
        {
            return;
        }
        // SAFETY: this thread moved the gate from READY to BUSY, so it alone has the core.
        let core = unsafe { &mut *self.core.get() };
        let cycle = AssertUnwindSafe(|| {
            if let Some(core) = core {
                // SAFETY: forwarded from the caller.
                unsafe { core.run(input, output, time) };
            }
        });
        let next = match catch_unwind(cycle) {
            Ok(()) => READY,
            Err(_) => {
                // SAFETY: `output` is writable (caller).
                unsafe { silence(output) };
                FAILED
            }
        };
        self.state.store(next, Ordering::Release);
    }

    /// Closes the gate, waiting for a cycle under way, and takes the callback out. `None` if it
    /// was closed before. Must not be called on the IO thread.
    pub(crate) fn close(&self) -> Option<Box<dyn AudioCallback>> {
        let (enter, fail) = (Ordering::Acquire, Ordering::Relaxed);
        loop {
            match self.state.load(Ordering::Relaxed) {
                CLOSED => return None,
                BUSY => thread::sleep(Duration::from_micros(200)),
                idle => {
                    if self
                        .state
                        .compare_exchange(idle, CLOSED, enter, fail)
                        .is_ok()
                    {
                        break;
                    }
                }
            }
        }
        // SAFETY: this thread moved the gate to CLOSED from a state in which no thread has the
        // core, and nothing leaves CLOSED.
        let core = unsafe { &mut *self.core.get() }.take();
        core.map(|c| c.callback)
    }
}
