// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The one callback the manager gives its device, which runs every registered callback.
//!
//! [`Mixer`] is the manager's side and lives as long as it. [`Engine`] is the callback itself:
//! a device drops the callback of a failed start, so each start gets a new one.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Instant;

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_audio_basics::AudioBuffer;
use syrp_device_api::{AudioCallback, AudioDeviceSetup, DeviceRtCtx};
use syrp_rt::{Collector, HandoffReader, RtHandoff};

use crate::monitor::{Monitor, TestSound};

/// Every change empties the collector first, and the audio thread retires at most one list per
/// change, so this never fills up.
const RETIRED_LISTS: usize = 4;

/// Identifies a callback registered with
/// [`add_audio_callback`](crate::AudioDeviceManager::add_audio_callback). No two registrations
/// in a process share an id.
///
/// ```
/// use syrp_devices::AudioDeviceManager;
/// use syrp_loop_api::{ManualLoop, MessageLoop};
/// # use syrp_audio_api::{AudioBlock as In, AudioBlockMut as Out};
/// # use syrp_device_api::{AudioCallback, DeviceRtCtx};
/// # fn silence() -> Box<dyn AudioCallback> {
/// #     Box::new(|_: In<'_, f32>, _: Out<'_, f32>, _: &mut DeviceRtCtx<'_>| {})
/// # }
/// let lp = ManualLoop::new();
/// lp.with_token(|mt| {
///     let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
///     let a = manager.add_audio_callback(mt, silence());
///     let b = manager.add_audio_callback(mt, silence());
///     assert_ne!(a, b);
/// });
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CallbackId(u64);

type BoxedCallback = Box<dyn AudioCallback>;

/// One registered callback, shared by the message thread and the audio thread.
///
/// `busy` gives whoever set it sole use of `callback`. The audio thread only ever tries once,
/// and leaves the callback out of the block if that fails; the message thread waits, which
/// takes one call of `process` at the most. The callback is `None` once removed.
struct Slot {
    id: CallbackId,
    busy: AtomicBool,
    callback: UnsafeCell<Option<BoxedCallback>>,
}

// SAFETY: a shared `Slot` gives access to `callback` in one place only, `try_with`, which lets
// one thread in at a time and orders their accesses with the Acquire and Release of `busy`. The
// callback thus only moves between threads, and it is `Send`. The other fields are `Sync`.
unsafe impl Sync for Slot {}

impl Slot {
    fn new(id: CallbackId, callback: BoxedCallback) -> Self {
        Slot {
            id,
            busy: AtomicBool::new(false),
            callback: UnsafeCell::new(Some(callback)),
        }
    }

    /// Runs `f` on the callback, or returns `None` if another thread is using it. Wait-free
    /// apart from `f`.
    fn try_with<R>(&self, f: impl FnOnce(&mut Option<BoxedCallback>) -> R) -> Option<R> {
        /// Clears the flag, also when `f` panics.
        struct Release<'a>(&'a AtomicBool);
        impl Drop for Release<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        if self.busy.swap(true, Ordering::Acquire) {
            return None;
        }
        let _release = Release(&self.busy);
        // SAFETY: `busy` was clear and is now set, and every access goes through here, so no
        // other reference to the callback exists until `_release` clears it again. A nested
        // call for the same slot finds the flag set and does not get here.
        Some(f(unsafe { &mut *self.callback.get() }))
    }

    /// As `try_with`, but waits for the other thread. Not for the audio thread.
    fn with<R>(&self, mut f: impl FnMut(&mut Option<BoxedCallback>) -> R) -> R {
        loop {
            if let Some(result) = self.try_with(&mut f) {
                return result;
            }
            thread::yield_now();
        }
    }
}

type Slots = Vec<Arc<Slot>>;

struct Control {
    slots: Slots,
    /// The way to the newest engine.
    writer: Option<RtHandoff<Slots>>,
    collector: Collector,
    /// What the device runs with, between its `about_to_start` and `stopped`.
    running: Option<AudioDeviceSetup>,
}

impl Control {
    fn publish(&mut self) {
        self.collector.collect();
        if let Some(writer) = &self.writer {
            writer.publish(Box::new(self.slots.clone()));
        }
    }
}

/// The manager's side: the registered callbacks.
pub(crate) struct Mixer {
    pub(crate) monitor: Monitor,
    control: Mutex<Control>,
}

impl Mixer {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Mixer {
            monitor: Monitor::default(),
            control: Mutex::new(Control {
                slots: Slots::new(),
                writer: None,
                collector: Collector::new(),
                running: None,
            }),
        })
    }

    /// Everything stays consistent if a callback panics under the lock, so poisoning is
    /// ignored. The audio thread never comes here.
    fn control(&self) -> MutexGuard<'_, Control> {
        self.control.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A callback to start the device with. Only the newest one learns of later changes.
    pub(crate) fn engine(self: &Arc<Self>) -> Box<dyn AudioCallback> {
        let mut control = self.control();
        control.collector.collect();
        let retired = control.collector.handle(RETIRED_LISTS);
        let (writer, slots) = RtHandoff::new(Box::new(control.slots.clone()), retired);
        control.writer = Some(writer);
        Box::new(Engine {
            mixer: Arc::clone(self),
            slots,
            scratch: AudioBuffer::default(),
            test_sound: TestSound::new(&self.monitor),
        })
    }

    pub(crate) fn add(&self, mut callback: BoxedCallback) -> CallbackId {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let id = CallbackId(NEXT_ID.fetch_add(1, Ordering::Relaxed));
        let mut control = self.control();
        if let Some(setup) = &control.running {
            callback.about_to_start(setup);
        }
        control.slots.push(Arc::new(Slot::new(id, callback)));
        control.publish();
        id
    }

    pub(crate) fn remove(&self, id: CallbackId) -> Option<BoxedCallback> {
        let mut control = self.control();
        let index = control.slots.iter().position(|slot| slot.id == id)?;
        let slot = control.slots.remove(index);
        control.publish();
        // The audio thread may still hold the old list, but finds the slot empty from here on.
        let mut callback = slot.with(Option::take)?;
        if control.running.is_some() {
            callback.stopped();
        }
        Some(callback)
    }
}

/// The audio thread's side.
struct Engine {
    mixer: Arc<Mixer>,
    slots: HandoffReader<Slots>,
    /// One block of output, for every callback but the first.
    scratch: AudioBuffer<f32>,
    test_sound: TestSound,
}

impl AudioCallback for Engine {
    fn about_to_start(&mut self, setup: &AudioDeviceSetup) {
        let (channels, frames) = (setup.outputs().count(), setup.buffer_size());
        // Without memory for it, only the first callback is heard.
        self.scratch = AudioBuffer::new(channels as usize, frames as usize).unwrap_or_default();
        let mut control = self.mixer.control();
        control.running = Some(*setup);
        self.mixer.monitor.reset();
        for slot in &control.slots {
            slot.with(|callback| {
                if let Some(callback) = callback {
                    callback.about_to_start(setup);
                }
            });
        }
    }

    fn process(
        &mut self,
        input: AudioBlock<'_, f32>,
        mut output: AudioBlockMut<'_, f32>,
        rt: &mut DeviceRtCtx<'_>,
    ) {
        let begin = Instant::now();
        let frames = output.frames();
        let rate = rt.sample_rate();
        let seconds = frames as f64 / rate;
        let monitor = &self.mixer.monitor;
        monitor.measure_input(input, seconds);
        let fits = self.scratch.frames() >= frames && self.scratch.channels() == output.channels();
        let mut first = true;
        for slot in self.slots.latest() {
            slot.try_with(|callback| {
                let Some(callback) = callback else { return };
                if first {
                    // The output is still silent, so this one can render straight into it.
                    first = false;
                    callback.process(input, output.reborrow(), rt);
                } else if fits {
                    let mut scratch = self.scratch.as_block_mut().into_slice_frames(0..frames);
                    scratch.fill(0.0);
                    callback.process(input, scratch.reborrow(), rt);
                    for channel in 0..output.channels() {
                        let sum = output.channel_mut(channel).iter_mut();
                        sum.zip(scratch.channel(channel)).for_each(|(y, x)| *y += x);
                    }
                }
            });
        }
        self.test_sound.mix(monitor, output.reborrow(), rate);
        monitor.measure_output(output.as_block(), seconds);
        monitor.add_block(begin.elapsed(), seconds);
    }

    fn stopped(&mut self) {
        let mut control = self.mixer.control();
        control.running = None;
        self.mixer.monitor.reset();
        for slot in &control.slots {
            slot.with(|callback| {
                if let Some(callback) = callback {
                    callback.stopped();
                }
            });
        }
    }
}
