// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The one callback the manager gives its device, which runs every registered callback.
//!
//! [`Mixer`] is the manager's side and lives as long as it. [`Engine`] is the callback itself:
//! a device drops the callback of a failed start, so each start gets a new one.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_audio_basics::AudioBuffer;
use syrp_device_api::{AudioCallback, AudioDeviceSetup, DeviceRtCtx};
use syrp_rt::{Collector, HandoffReader, RtHandoff};

use crate::exclusive::{Exclusive, RETIRED};
use crate::monitor::{Monitor, TestSound};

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

/// One registered callback, shared by the message thread and the audio thread, which leaves it
/// out of a block while the message thread uses it. The callback is `None` once removed.
struct Slot {
    id: CallbackId,
    callback: Exclusive<Option<BoxedCallback>>,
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
        let retired = control.collector.handle(RETIRED);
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
        control.slots.push(Arc::new(Slot {
            id,
            callback: Exclusive::new(Some(callback)),
        }));
        control.publish();
        id
    }

    pub(crate) fn remove(&self, id: CallbackId) -> Option<BoxedCallback> {
        let mut control = self.control();
        let index = control.slots.iter().position(|slot| slot.id == id)?;
        let slot = control.slots.remove(index);
        control.publish();
        // The audio thread may still hold the old list, but finds the slot empty from here on.
        let mut callback = slot.callback.with(Option::take)?;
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
            slot.callback.with(|callback| {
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
            slot.callback.try_with(|callback| {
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
            slot.callback.with(|callback| {
                if let Some(callback) = callback {
                    callback.stopped();
                }
            });
        }
    }
}
