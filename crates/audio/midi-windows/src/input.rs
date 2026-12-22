// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! An open input: the driver-side sink, the buffer cycle and the contract's `MidiInput`.

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use syrp_device_api::{DeviceError, DeviceInfo, MidiInput, MidiInputCallback};

use crate::codec::{SysExAssembler, unpack_short, unwrap_millis};
use crate::driver::{BUFFER_COUNT, InputEvent, InputPort, Result, WinMmDriver};

enum Refill {
    Slot(usize),
    Quit,
}

/// Receives driver events for one input and passes whole messages to the user's callback.
///
/// `handle` makes no driver call, since WinMM forbids that inside its callback: a buffer that
/// comes back goes to the port's refill thread, which queues it again.
pub(crate) struct InputSink {
    driver: Arc<dyn WinMmDriver>,
    running: AtomicBool,
    /// Buffers the driver holds. Raised only after a buffer is queued, so it never
    /// overstates them.
    queued: AtomicIsize,
    refill: SyncSender<Refill>,
    state: Mutex<SinkState>,
}

struct SinkState {
    callback: Box<dyn MidiInputCallback>,
    sysex: SysExAssembler,
    /// When input started, in performance-counter seconds.
    started_at: f64,
}

impl InputSink {
    /// Handles one driver event, calling the user's callback on this thread.
    pub(crate) fn handle(&self, event: InputEvent<'_>) {
        if self.running.load(Ordering::Acquire) {
            self.deliver(event);
        }
        if let InputEvent::Long { slot, .. } = event {
            self.queued.fetch_sub(1, Ordering::AcqRel);
            // Never full: there is room for every buffer and the quit request. It fails only
            // while the port closes, when the buffer is not needed again.
            let _ = self.refill.try_send(Refill::Slot(slot));
        }
    }

    fn deliver(&self, event: InputEvent<'_>) {
        // Poisoned means the user's callback panicked: it is not called again.
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let SinkState {
            callback,
            sysex,
            started_at,
        } = &mut *state;
        let start = *started_at;
        let seconds = |millis| start + unwrap_millis(millis, self.driver.now() - start);
        match event {
            InputEvent::Short { word, millis } => {
                let Some(message) = unpack_short(word) else {
                    return;
                };
                if word & 0xFF < 0xF8 {
                    sysex.abort(); // any status but real-time ends a SysEx
                }
                callback.message(&message.with_timestamp(seconds(millis)));
            }
            InputEvent::Long { valid: false, .. } => sysex.abort(),
            InputEvent::Long { bytes, millis, .. } => {
                sysex.feed(bytes, seconds(millis), |m| callback.message(&m));
                // This was the driver's last buffer: WinMM discards SysEx data until another
                // is queued, so an unfinished message may have a hole. Drop it.
                if self.queued.load(Ordering::Acquire) <= 1 {
                    sysex.abort();
                }
            }
        }
    }
}

/// An open WinMM input.
pub(crate) struct OpenInput {
    info: DeviceInfo,
    sink: Arc<InputSink>,
    removed: Arc<AtomicBool>,
    /// `Some` until drop, which must join the refill thread before closing the port.
    port: Option<Arc<dyn InputPort>>,
    refill_thread: Option<JoinHandle<()>>,
}

impl OpenInput {
    pub(crate) fn open(
        driver: &Arc<dyn WinMmDriver>,
        index: u32,
        info: DeviceInfo,
        callback: Box<dyn MidiInputCallback>,
        removed: Arc<AtomicBool>,
    ) -> Result<Self> {
        let (refill, returned) = sync_channel(BUFFER_COUNT + 1);
        let sink = Arc::new(InputSink {
            driver: Arc::clone(driver),
            running: AtomicBool::new(false),
            queued: AtomicIsize::new(0),
            refill,
            state: Mutex::new(SinkState {
                callback,
                sysex: SysExAssembler::default(),
                started_at: 0.0,
            }),
        });
        let port = driver.open_input(index, Arc::clone(&sink))?;
        for slot in 0..BUFFER_COUNT {
            port.queue(slot)?;
            sink.queued.fetch_add(1, Ordering::AcqRel);
        }
        let (thread_port, thread_sink) = (Arc::clone(&port), Arc::clone(&sink));
        let refill_thread =
            std::thread::spawn(move || refill_loop(&*thread_port, &thread_sink, &returned));
        Ok(OpenInput {
            info,
            sink,
            removed,
            port: Some(port),
            refill_thread: Some(refill_thread),
        })
    }
}

fn refill_loop(port: &dyn InputPort, sink: &InputSink, returned: &Receiver<Refill>) {
    while let Ok(Refill::Slot(slot)) = returned.recv() {
        // Queueing fails only once the device has gone, when nothing more will arrive.
        if port.queue(slot).is_ok() {
            sink.queued.fetch_add(1, Ordering::AcqRel);
        }
    }
}

impl MidiInput for OpenInput {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn start(&mut self) -> std::result::Result<(), DeviceError> {
        if self.removed.load(Ordering::Acquire) {
            return Err(DeviceError::Disconnected);
        }
        let Some(port) = &self.port else {
            return Err(DeviceError::NotOpen);
        };
        if self.sink.running.load(Ordering::Acquire) {
            return Ok(());
        }
        {
            let mut state = self
                .sink
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.sysex.abort();
            state.started_at = self.sink.driver.now();
        }
        self.sink.running.store(true, Ordering::Release);
        port.start().map_err(|e| {
            self.sink.running.store(false, Ordering::Release);
            e.into()
        })
    }

    fn stop(&mut self) {
        if self.sink.running.swap(false, Ordering::AcqRel)
            && let Some(port) = &self.port
        {
            // Delivery has stopped already; a failure here means the device has gone.
            let _ = port.stop();
        }
    }
}

impl Drop for OpenInput {
    fn drop(&mut self) {
        self.stop();
        // End the refill thread first, so no buffer is queued while the port closes.
        let _ = self.sink.refill.send(Refill::Quit);
        if let Some(thread) = self.refill_thread.take() {
            let _ = thread.join();
        }
        self.port = None;
    }
}
