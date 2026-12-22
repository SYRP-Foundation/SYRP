// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `MidiDeviceType` over any [`PortSource`]: enumeration, opening and hot-plug.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread::JoinHandle;
use std::time::Duration;

use syrp_device_api::{
    DeviceChange, DeviceChangeNotifier, DeviceError, DeviceId, DeviceInfo, MidiDeviceType,
    MidiInput, MidiInputCallback, MidiOutput,
};
use syrp_midi::MidiMessage;

use crate::WindowsMidiError;
use crate::driver::{ChangeSignal, Direction, Result};

/// A MIDI API: what [`Backend`] needs to know of WinMM or Windows MIDI Services.
pub(crate) trait PortSource: Send + Sync {
    fn name(&self) -> &'static str;
    /// The ports present now, with unique ids.
    fn list(&self, direction: Direction) -> Vec<DeviceInfo>;
    /// Ids of what can be opened besides the listed ports.
    fn other_ids(&self) -> Vec<DeviceId> {
        Vec::new()
    }
    /// Opens an input, stopped. `removed` is set when its device goes away.
    fn open_input(
        &self,
        id: &DeviceId,
        callback: Box<dyn MidiInputCallback>,
        removed: Arc<AtomicBool>,
    ) -> Result<Box<dyn MidiInput>>;
    fn open_output(&self, id: &DeviceId) -> Result<(DeviceInfo, Box<dyn Sender>)>;
    /// Calls `signal` on device changes until the returned guard is dropped.
    fn watch(&self, signal: ChangeSignal) -> Result<Box<dyn Send>>;
}

/// The sending half of an open output.
pub(crate) trait Sender: Send {
    fn send(&mut self, message: &MidiMessage) -> Result<()>;
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) struct Backend {
    shared: Arc<Shared>,
    delays: &'static [Duration],
    watcher: Mutex<Option<Watcher>>,
}

struct Shared {
    source: Box<dyn PortSource>,
    notifier: Mutex<Option<DeviceChangeNotifier>>,
    last_error: Arc<Mutex<Option<WindowsMidiError>>>,
    /// What the last scan found.
    known: Mutex<Scan>,
    /// The "device was removed" flags of ports opened here.
    open: Mutex<Vec<(DeviceId, Weak<AtomicBool>)>>,
}

struct Watcher {
    /// Dropping it ends the driver's notifications, and with them the thread.
    guard: Option<Box<dyn Send>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.guard = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Default)]
struct Scan {
    ports: Vec<DeviceId>,
    others: Vec<DeviceId>,
}

impl Scan {
    fn ids(&self) -> impl Iterator<Item = &DeviceId> {
        self.ports.iter().chain(&self.others)
    }
}

impl Shared {
    fn scan(&self) -> Scan {
        let ports = [Direction::Input, Direction::Output]
            .into_iter()
            .flat_map(|d| self.source.list(d))
            .map(|info| info.id().clone())
            .collect();
        let others = self.source.other_ids();
        Scan { ports, others }
    }

    fn track(&self, id: &DeviceId) -> Arc<AtomicBool> {
        let removed = Arc::new(AtomicBool::new(false));
        let mut open = lock(&self.open);
        open.retain(|(_, flag)| flag.strong_count() > 0);
        open.push((id.clone(), Arc::downgrade(&removed)));
        removed
    }

    fn rescan(&self) {
        let now = self.scan();
        let mut known = lock(&self.known);
        for gone in known.ids().filter(|id| !now.ids().any(|n| n == *id)) {
            for (_, flag) in lock(&self.open).iter().filter(|(open, _)| open == gone) {
                if let Some(flag) = flag.upgrade() {
                    flag.store(true, Ordering::Release);
                }
            }
        }
        let notifier = lock(&self.notifier).clone();
        let notify = |change| {
            if let Some(n) = &notifier {
                n.notify(change);
            }
        };
        for id in known.ports.iter().filter(|id| !now.ports.contains(id)) {
            notify(DeviceChange::Removed(id.clone()));
        }
        for id in now.ports.iter().filter(|id| !known.ports.contains(id)) {
            notify(DeviceChange::Added(id.clone()));
        }
        *known = now;
    }

    fn record<T>(&self, result: Result<T>) -> std::result::Result<T, DeviceError> {
        result.map_err(|e| {
            *lock(&self.last_error) = Some(e);
            e.into()
        })
    }
}

/// Rescans after each signal at every delay in turn, starting over when another arrives.
fn watch_loop(shared: &Shared, delays: &[Duration], signals: &Receiver<()>) {
    while signals.recv().is_ok() {
        let mut next = 0;
        while let Some(&delay) = delays.get(next) {
            match signals.recv_timeout(delay) {
                Ok(()) => next = 0,
                Err(RecvTimeoutError::Timeout) => {
                    shared.rescan();
                    next += 1;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

impl Backend {
    pub(crate) fn new(source: Box<dyn PortSource>, delays: &'static [Duration]) -> Self {
        Backend {
            shared: Arc::new(Shared {
                source,
                notifier: Mutex::default(),
                last_error: Arc::default(),
                known: Mutex::default(),
                open: Mutex::default(),
            }),
            delays,
            watcher: Mutex::new(None),
        }
    }

    pub(crate) fn last_error(&self) -> Option<WindowsMidiError> {
        *lock(&self.shared.last_error)
    }

    /// The flag that is set when the device with `id` goes away.
    pub(crate) fn track(&self, id: &DeviceId) -> Arc<AtomicBool> {
        self.ensure_watcher();
        self.shared.track(id)
    }

    /// An output that reports its errors here.
    pub(crate) fn output(
        &self,
        info: DeviceInfo,
        sender: Box<dyn Sender>,
        removed: Arc<AtomicBool>,
    ) -> Box<dyn MidiOutput> {
        Box::new(OpenOutput {
            info,
            sender,
            removed,
            last_error: Arc::clone(&self.shared.last_error),
        })
    }

    /// Starts watching for device changes, once. Without it ports still work, but report a
    /// removed device only when a call fails, so an error is recorded and not returned.
    fn ensure_watcher(&self) {
        let mut watcher = lock(&self.watcher);
        if watcher.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let signal = Box::new(move || {
            let _ = tx.send(());
        });
        let Ok(guard) = self.shared.record(self.shared.source.watch(signal)) else {
            return;
        };
        // Listed after watching began, so a change in between is not missed.
        *lock(&self.shared.known) = self.shared.scan();
        let (shared, delays) = (Arc::clone(&self.shared), self.delays);
        *watcher = Some(Watcher {
            guard: Some(guard),
            thread: Some(std::thread::spawn(move || {
                watch_loop(&shared, delays, &rx);
            })),
        });
    }
}

impl MidiDeviceType for Backend {
    fn name(&self) -> &str {
        self.shared.source.name()
    }

    fn inputs(&self) -> Vec<DeviceInfo> {
        self.shared.source.list(Direction::Input)
    }

    fn outputs(&self) -> Vec<DeviceInfo> {
        self.shared.source.list(Direction::Output)
    }

    fn open_input(
        &self,
        id: &DeviceId,
        callback: Box<dyn MidiInputCallback>,
    ) -> std::result::Result<Box<dyn MidiInput>, DeviceError> {
        let removed = self.track(id);
        let opened = self.shared.source.open_input(id, callback, removed);
        self.shared.record(opened)
    }

    fn open_output(&self, id: &DeviceId) -> std::result::Result<Box<dyn MidiOutput>, DeviceError> {
        let removed = self.track(id);
        let (info, sender) = self.shared.record(self.shared.source.open_output(id))?;
        Ok(self.output(info, sender, removed))
    }

    fn set_change_notifier(&self, notifier: Option<DeviceChangeNotifier>) {
        let watch = notifier.is_some();
        *lock(&self.shared.notifier) = notifier;
        if watch {
            self.ensure_watcher();
        }
    }
}

struct OpenOutput {
    info: DeviceInfo,
    sender: Box<dyn Sender>,
    removed: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<WindowsMidiError>>>,
}

impl MidiOutput for OpenOutput {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn send(&mut self, message: &MidiMessage) -> std::result::Result<(), DeviceError> {
        let sent = if self.removed.load(Ordering::Acquire) {
            Err(WindowsMidiError::PortRemoved)
        } else {
            self.sender.send(message)
        };
        sent.map_err(|e| {
            *lock(&self.last_error) = Some(e);
            e.into()
        })
    }
}
