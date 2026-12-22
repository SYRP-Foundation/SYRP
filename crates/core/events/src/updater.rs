// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `Updater` and `LockingUpdater` (B3): the flushable coalescers behind JUCE's `AsyncUpdater`
//! and `LockingAsyncUpdater`, built on a `TaskSender`.

use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use syrp_loop_api::{MessageThread, Task, TaskSender};

type Callback = Box<dyn FnMut(&MessageThread<'_>) + Send>;

struct Core {
    /// An update is requested and has not run.
    pending: AtomicBool,
    /// A task is queued that will look at `pending`; keeps at most one in the queue.
    posted: AtomicBool,
    /// The callback is running (set and read only on the message thread).
    running: AtomicBool,
    /// Held for the whole callback, so a locking cancel can wait for it.
    callback: Mutex<Callback>,
    sender: TaskSender,
}

impl Core {
    fn lock(&self) -> MutexGuard<'_, Callback> {
        self.callback.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs the callback if an update is pending. Message thread only; a call from inside the
    /// callback does nothing (the update stays pending and its task runs it later).
    fn run_if_pending(&self, mt: &MessageThread<'_>) {
        if self.running.load(SeqCst) {
            return;
        }
        let mut callback = self.lock();
        if self.pending.swap(false, SeqCst) {
            self.running.store(true, SeqCst);
            let _reset = Reset(&self.running);
            callback(mt);
        }
    }
}

/// Clears the running flag even if the callback panics.
struct Reset<'a>(&'a AtomicBool);

impl Drop for Reset<'_> {
    fn drop(&mut self) {
        self.0.store(false, SeqCst);
    }
}

/// Many [`trigger`](Updater::trigger)s, one callback on the message thread, and a
/// [`flush`](Updater::flush) that runs a pending update at once (JUCE's `AsyncUpdater`).
///
/// It adds `flush` to the contract's [`Coalescer`](syrp_loop_api::Coalescer). `trigger`,
/// `cancel` and `is_pending` work from any thread (the updater is `Send + Sync`; share it with
/// an `Arc`); the callback always runs on the message thread. A trigger made during the
/// callback schedules one more run. Dropping the updater cancels a pending update. At most one
/// task is queued at a time.
/// ```
/// use std::sync::Arc;
/// use std::sync::atomic::{AtomicUsize, Ordering};
/// use syrp_events::Updater;
/// use syrp_loop_api::{ManualLoop, MessageLoop};
/// let lp = ManualLoop::new();
/// let calls = Arc::new(AtomicUsize::new(0));
/// let c = calls.clone();
/// let up = Updater::new(lp.task_sender(), move |_mt| _ = c.fetch_add(1, Ordering::Relaxed));
/// (0..100).for_each(|_| up.trigger());
/// lp.with_token(|mt| up.flush(mt));
/// assert_eq!(calls.load(Ordering::Relaxed), 1);
/// lp.run_until_idle().unwrap(); // the queued task finds nothing pending
/// assert_eq!(calls.load(Ordering::Relaxed), 1);
/// ```
#[doc(alias = "AsyncUpdater")]
pub struct Updater {
    core: Arc<Core>,
}

impl Updater {
    /// An updater that posts through `sender` and runs `f` on that loop's message thread.
    /// ```
    /// # use syrp_events::Updater; use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let up = Updater::new(ManualLoop::new().task_sender(), |_mt| {});
    /// assert!(!up.is_pending());
    /// ```
    pub fn new(sender: TaskSender, f: impl FnMut(&MessageThread<'_>) + Send + 'static) -> Self {
        Updater {
            core: Arc::new(Core {
                pending: AtomicBool::new(false),
                posted: AtomicBool::new(false),
                running: AtomicBool::new(false),
                callback: Mutex::new(Box::new(f)),
                sender,
            }),
        }
    }

    /// Requests an update. Any thread; never blocks and never runs the callback inline.
    /// ```
    /// # use syrp_events::Updater; use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let lp = ManualLoop::new();
    /// let up = Updater::new(lp.task_sender(), |_mt| {});
    /// (up.trigger(), up.trigger());
    /// assert_eq!(lp.pending_tasks(), 1);
    /// ```
    #[doc(alias = "triggerAsyncUpdate")]
    pub fn trigger(&self) {
        // Ordering argument: the task clears `posted` before it reads `pending`, and a trigger
        // sets `pending` before it reads `posted`, so a trigger the task misses always posts.
        if self.core.pending.swap(true, SeqCst) || self.core.posted.swap(true, SeqCst) {
            return;
        }
        let weak: Weak<Core> = Arc::downgrade(&self.core);
        self.core.sender.post(Task::new(move |mt| {
            if let Some(core) = weak.upgrade() {
                core.posted.store(false, SeqCst);
                core.run_if_pending(mt);
            }
        }));
    }

    /// Withdraws a pending update. Any thread. A callback already running finishes; use
    /// [`LockingUpdater`] to wait for it.
    /// ```
    /// # use syrp_events::Updater; use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let lp = ManualLoop::new();
    /// let up = Updater::new(lp.task_sender(), |_mt| unreachable!());
    /// up.trigger();
    /// up.cancel();
    /// lp.run_until_idle().unwrap();
    /// ```
    #[doc(alias = "cancelPendingUpdate")]
    pub fn cancel(&self) {
        self.core.pending.store(false, SeqCst);
    }

    /// Whether an update is requested and has not run.
    /// ```
    /// # use syrp_events::Updater; use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let up = Updater::new(ManualLoop::new().task_sender(), |_mt| {});
    /// up.trigger();
    /// assert!(up.is_pending());
    /// ```
    #[doc(alias = "isUpdatePending")]
    #[must_use]
    pub fn is_pending(&self) -> bool {
        self.core.pending.load(SeqCst)
    }

    /// Runs a pending update now and clears it; does nothing if none is pending or when called
    /// from inside the callback itself (the update then runs from its queued task).
    /// ```
    /// # use syrp_events::Updater; use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let lp = ManualLoop::new();
    /// let up = Updater::new(lp.task_sender(), |_mt| {});
    /// up.trigger();
    /// lp.with_token(|mt| up.flush(mt));
    /// assert!(!up.is_pending());
    /// ```
    #[doc(alias = "handleUpdateNowIfNeeded")]
    pub fn flush(&self, mt: &MessageThread<'_>) {
        self.core.run_if_pending(mt);
    }
}

impl Drop for Updater {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// An [`Updater`] whose [`cancel`](LockingUpdater::cancel) waits (JUCE's
/// `LockingAsyncUpdater`): once `cancel` returns on any thread, no callback is running and
/// none will start until the next trigger. Called on the message thread, including from inside
/// the callback, `cancel` returns at once.
///
/// The callback runs under a lock that `cancel` takes from other threads, so the callback must
/// not wait on a thread that may be cancelling (that would deadlock). Dropping it cancels the
/// same way.
/// ```
/// use std::sync::Arc;
/// use syrp_events::LockingUpdater;
/// use syrp_loop_api::{ManualLoop, MessageLoop};
/// let lp = ManualLoop::new();
/// let up = Arc::new(LockingUpdater::new(lp.task_sender(), |_mt| unreachable!()));
/// let u = up.clone();
/// std::thread::spawn(move || { u.trigger(); u.cancel() }).join().unwrap();
/// lp.run_until_idle().unwrap();
/// ```
#[doc(alias = "LockingAsyncUpdater")]
pub struct LockingUpdater {
    updater: Updater,
}

impl LockingUpdater {
    /// A locking updater that posts through `sender` and runs `f` on the message thread.
    /// ```
    /// # use syrp_events::LockingUpdater; use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let up = LockingUpdater::new(ManualLoop::new().task_sender(), |_mt| {});
    /// assert!(!up.is_pending());
    /// ```
    pub fn new(sender: TaskSender, f: impl FnMut(&MessageThread<'_>) + Send + 'static) -> Self {
        LockingUpdater {
            updater: Updater::new(sender, f),
        }
    }

    /// Requests an update, as [`Updater::trigger`].
    /// ```
    /// # use syrp_events::LockingUpdater; use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let lp = ManualLoop::new();
    /// LockingUpdater::new(lp.task_sender(), |_mt| {}).trigger();
    /// assert_eq!(lp.pending_tasks(), 1);
    /// ```
    #[doc(alias = "triggerAsyncUpdate")]
    pub fn trigger(&self) {
        self.updater.trigger();
    }

    /// Withdraws a pending update and, off the message thread, waits for a running callback to
    /// return.
    /// ```
    /// # use syrp_events::LockingUpdater; use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let lp = ManualLoop::new();
    /// let up = LockingUpdater::new(lp.task_sender(), |_mt| {});
    /// up.trigger();
    /// up.cancel();
    /// assert!(!up.is_pending());
    /// ```
    #[doc(alias = "cancelPendingUpdate")]
    pub fn cancel(&self) {
        let core = &self.updater.core;
        core.pending.store(false, SeqCst);
        // Only the message thread runs the callback, so there it is either not running or
        // running beneath this very call: nothing to wait for.
        if !core.sender.is_message_thread() {
            drop(core.lock());
        }
    }

    /// Whether an update is requested and has not run.
    /// ```
    /// # use syrp_events::LockingUpdater; use syrp_loop_api::{ManualLoop, MessageLoop};
    /// assert!(!LockingUpdater::new(ManualLoop::new().task_sender(), |_| {}).is_pending());
    /// ```
    #[doc(alias = "isUpdatePending")]
    #[must_use]
    pub fn is_pending(&self) -> bool {
        self.updater.is_pending()
    }

    /// Runs a pending update now, as [`Updater::flush`].
    /// ```
    /// # use syrp_events::LockingUpdater; use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let lp = ManualLoop::new();
    /// let up = LockingUpdater::new(lp.task_sender(), |_mt| {});
    /// up.trigger();
    /// lp.with_token(|mt| up.flush(mt));
    /// assert!(!up.is_pending());
    /// ```
    #[doc(alias = "handleUpdateNowIfNeeded")]
    pub fn flush(&self, mt: &MessageThread<'_>) {
        self.updater.flush(mt);
    }
}

impl Drop for LockingUpdater {
    fn drop(&mut self) {
        self.cancel();
    }
}
