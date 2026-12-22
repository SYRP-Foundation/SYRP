// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Hot-plug: a thread that compares device lists whenever the sound device directory changes.

use std::sync::Arc;
use std::time::Duration;

use syrp_device_api::{DeviceChange, DeviceChangeNotifier, DeviceId};
use syrp_thread::{Thread, ThreadHandle};

use crate::AlsaError;
use crate::list;
use crate::pcm::{Backend, Errno};

/// How often the watch thread looks for a request to stop.
const POLL: Duration = Duration::from_millis(100);
/// A card appears as several device files, whose permissions change a moment later. The list
/// is read once nothing has happened for this long, or after `MAX_SETTLE` such waits.
const SETTLE: Duration = Duration::from_millis(100);
const MAX_SETTLE: u32 = 20;

/// Notices that sound devices may have come or gone.
pub(crate) trait CardWatch: Send + 'static {
    /// Blocks until something changed; `false` when `timeout` passed first.
    fn wait(&mut self, timeout: Duration) -> Result<bool, Errno>;
}

/// The devices and the default at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub ids: Vec<DeviceId>,
    pub default: Option<DeviceId>,
}

impl Snapshot {
    fn read<B: Backend>(backend: &B) -> Result<Self, AlsaError> {
        let devices = list::devices(backend)?;
        Ok(Snapshot {
            ids: devices.iter().map(|d| d.id().clone()).collect(),
            default: list::default_device(backend)?,
        })
    }

    /// What happened between `self` and `now`: removals, additions, then the default.
    pub fn changes(&self, now: &Self) -> Vec<DeviceChange> {
        let missing = |from: &Self, of: &Self| -> Vec<DeviceId> {
            let gone = of.ids.iter().filter(|id| !from.ids.contains(id));
            gone.cloned().collect()
        };
        let removed = missing(now, self).into_iter().map(DeviceChange::Removed);
        let added = missing(self, now).into_iter().map(DeviceChange::Added);
        let default = (self.default != now.default).then_some(DeviceChange::DefaultChanged);
        removed.chain(added).chain(default).collect()
    }
}

/// The running watch thread. Dropping it stops the thread and waits for it.
pub(crate) struct Watcher {
    _thread: ThreadHandle,
}

impl Watcher {
    pub fn start<B: Backend>(
        backend: Arc<B>,
        notifier: DeviceChangeNotifier,
    ) -> Result<Self, AlsaError> {
        let listing = |e: Errno| AlsaError::ListFailed { errno: e.0 };
        // Armed before the first list is read, so nothing in between is missed.
        let mut watch = backend.watch().map_err(listing)?;
        let mut known = Snapshot::read(&*backend)?;
        let thread = Thread::builder("syrp-alsa-watch")
            .spawn(move |thread| {
                while !thread.thread_should_exit() {
                    match watch.wait(POLL) {
                        Ok(false) => continue,
                        Ok(true) => {}
                        Err(Errno::INTR) => continue,
                        Err(_) => return,
                    }
                    let mut waits = 0;
                    while waits < MAX_SETTLE && watch.wait(SETTLE).unwrap_or(false) {
                        waits += 1;
                    }
                    // A list that cannot be read now is read again at the next change.
                    let Ok(now) = Snapshot::read(&*backend) else {
                        continue;
                    };
                    if thread.thread_should_exit() {
                        return;
                    }
                    for change in known.changes(&now) {
                        notifier.notify(change);
                    }
                    known = now;
                }
            })
            .map_err(|_| AlsaError::ThreadFailed)?;
        Ok(Watcher { _thread: thread })
    }
}
