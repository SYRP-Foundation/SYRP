//! Runs an `AudioCallback` on JACK's audio thread and hands it over without locks.
//!
//! The callback lives in a slot guarded by one atomic state. Control threads fill and empty the
//! slot; the audio thread claims it for the length of one cycle. The audio thread never waits:
//! when it cannot claim the slot it plays silence.

use std::cell::UnsafeCell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::time::Duration;

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_device_api::{AudioCallback, AudioDeviceSetup, DeviceError, DeviceRtCtx};

use crate::server::{PortIo, lock};

/// The slot is empty; control threads may write it.
const EMPTY: u8 = 0;
/// The slot holds a callback; either side may claim it.
const READY: u8 = 1;
/// The audio thread is running the callback.
const BUSY: u8 = 2;

/// A callback with its planar scratch buffers, `stride` frames per channel.
struct Running {
    callback: Box<dyn AudioCallback>,
    input: Vec<f32>,
    output: Vec<f32>,
    channels: (usize, usize),
    stride: usize,
    rate: f64,
    position: u64,
}

impl Running {
    fn new(callback: Box<dyn AudioCallback>, setup: &AudioDeviceSetup) -> Self {
        let stride = setup.buffer_size() as usize;
        let channels = (
            setup.inputs().count() as usize,
            setup.outputs().count() as usize,
        );
        Running {
            callback,
            input: vec![0.0; channels.0 * stride],
            output: vec![0.0; channels.1 * stride],
            channels,
            stride,
            rate: setup.sample_rate(),
            position: 0,
        }
    }

    /// Runs one cycle. A cycle longer than the open buffer size (the server's size can change
    /// at any time) is split, so the callback never sees more than it was promised.
    fn run(&mut self, frames: usize, io: &mut dyn PortIo) {
        let (ins, outs) = self.channels;
        let mut offset = 0;
        while offset < frames && self.stride > 0 {
            let n = self.stride.min(frames - offset);
            for (c, dst) in self.input.chunks_exact_mut(self.stride).enumerate() {
                io.read(c, offset, &mut dst[..n]);
            }
            self.output.fill(0.0);
            let blocks = (
                AudioBlock::new(&self.input, ins, n, self.stride),
                AudioBlockMut::new(&mut self.output, outs, n, self.stride),
            );
            if let (Ok(input), Ok(output)) = blocks {
                let mut rt = DeviceRtCtx::new(self.position, self.rate);
                self.callback.process(input, output, &mut rt);
            }
            for (c, src) in self.output.chunks_exact(self.stride).enumerate() {
                io.write(c, offset, &src[..n]);
            }
            offset += n;
            self.position += n as u64;
        }
    }
}

/// The state one open device shares with its audio thread and with the monitor thread.
pub(crate) struct Engine {
    state: AtomicU8,
    /// Set while a control thread wants the slot, so a busy audio thread cannot starve it.
    hold: AtomicBool,
    slot: UnsafeCell<Option<Running>>,
    xruns: AtomicU64,
    lost: AtomicBool,
    /// Serialises control threads. Holds the callback of a lost device, already `stopped`,
    /// until `take` collects it. The audio thread never locks it.
    retired: Mutex<Option<Box<dyn AudioCallback>>>,
}

// SAFETY: `slot` is the only field that is not `Sync`. It is accessed only by the thread that
// moved `state` out of READY (compare-exchange, Acquire) or, while EMPTY, by the control thread
// that holds `retired`; its contents are `Send`.
unsafe impl Sync for Engine {}

impl Engine {
    pub(crate) fn new() -> Self {
        Engine {
            state: AtomicU8::new(EMPTY),
            hold: AtomicBool::new(false),
            slot: UnsafeCell::new(None),
            xruns: AtomicU64::new(0),
            lost: AtomicBool::new(false),
            retired: Mutex::new(None),
        }
    }

    /// Audio thread: runs the callback, or silence when there is none.
    pub(crate) fn process(&self, frames: usize, io: &mut dyn PortIo) {
        let claimed = !self.hold.load(Ordering::Relaxed)
            && self
                .state
                .compare_exchange(READY, BUSY, Ordering::Acquire, Ordering::Relaxed)
                .is_ok();
        if !claimed {
            io.silence();
            return;
        }
        // SAFETY: the exchange above moved the state from READY to BUSY, so this thread owns
        // the slot until it stores READY again.
        let slot = unsafe { &mut *self.slot.get() };
        if let Some(running) = slot {
            running.run(frames, io);
        }
        self.state.store(READY, Ordering::Release);
    }

    pub(crate) fn add_xrun(&self) {
        self.xruns.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn xruns(&self) -> u64 {
        self.xruns.load(Ordering::Relaxed)
    }

    /// Marks the server as gone. Only atomics: JACK calls it like a signal handler.
    pub(crate) fn set_lost(&self) {
        self.lost.store(true, Ordering::Release);
    }

    pub(crate) fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    pub(crate) fn is_running(&self) -> bool {
        !self.is_lost() && self.state.load(Ordering::Relaxed) != EMPTY
    }

    /// Prepares `callback` and gives it to the audio thread.
    pub(crate) fn start(
        &self,
        mut callback: Box<dyn AudioCallback>,
        setup: &AudioDeviceSetup,
    ) -> Result<(), DeviceError> {
        if self.is_lost() {
            return Err(DeviceError::Disconnected);
        }
        if self.is_running() {
            return Err(DeviceError::AlreadyRunning);
        }
        callback.about_to_start(setup);
        let mut running = Running::new(callback, setup);
        let guard = lock(&self.retired);
        // `retire` runs after `lost` is set and takes the same lock, so a callback installed
        // here while `lost` is false is always found by a later `retire`.
        if self.is_lost() {
            drop(guard);
            running.callback.stopped();
            return Err(DeviceError::Disconnected);
        }
        // SAFETY: the state is EMPTY (only `start` fills the slot, its caller has exclusive
        // access to the device, and it was EMPTY above), so the audio thread cannot claim the
        // slot, and the lock keeps other control threads out.
        unsafe { *self.slot.get() = Some(running) };
        self.state.store(READY, Ordering::Release);
        Ok(())
    }

    /// Takes the callback back from the audio thread, waiting for a cycle in progress.
    fn reclaim(&self) -> Option<Box<dyn AudioCallback>> {
        self.hold.store(true, Ordering::Relaxed);
        let running = loop {
            match self
                .state
                .compare_exchange(READY, EMPTY, Ordering::Acquire, Ordering::Relaxed)
            {
                // SAFETY: the state went from READY to EMPTY, so the audio thread cannot claim
                // the slot, and every caller holds the `retired` lock.
                Ok(_) => break unsafe { (*self.slot.get()).take() },
                Err(EMPTY) => break None,
                Err(_) => std::thread::sleep(Duration::from_micros(100)),
            }
        };
        self.hold.store(false, Ordering::Relaxed);
        running.map(|r| r.callback)
    }

    /// Stops the callback and returns it, or returns the one `retire` stopped earlier.
    pub(crate) fn take(&self) -> Option<Box<dyn AudioCallback>> {
        let mut retired = lock(&self.retired);
        match self.reclaim() {
            Some(mut callback) => {
                callback.stopped();
                Some(callback)
            }
            None => retired.take(),
        }
    }

    /// Stops the callback of a lost device and keeps it for `take`.
    pub(crate) fn retire(&self) {
        let mut retired = lock(&self.retired);
        if let Some(mut callback) = self.reclaim() {
            callback.stopped();
            *retired = Some(callback);
        }
    }
}
