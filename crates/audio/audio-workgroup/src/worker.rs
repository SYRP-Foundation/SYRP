// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Audio worker threads, and keeping them in the device's workgroup when it changes.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};

use syrp_loop_api::MessageThread;
use syrp_thread::{Thread, ThreadContext, ThreadError, ThreadHandle};

use crate::{
    AudioWorkgroup, RealtimeRequest, SchedulingGrant, WorkgroupError, WorkgroupToken,
    promote_current_thread,
};

/// Spawns a thread with [`syrp_thread`], applies [`promote_current_thread`] on it, then runs
/// `f`. Unlike `ThreadBuilder::realtime`, this also asks rtkit on Linux and joins the request's
/// workgroup. Promotion and membership last until `f` returns.
///
/// Waits for the promotion, and returns its grant with the thread's handle. As ever, a refusal
/// is a grant value, not an error. Fails with `SYRP-THREAD-0104` if the OS cannot create the
/// thread, and with [`promote_current_thread`]'s errors; `f` does not run then.
///
/// A worker that follows a device's changing workgroup leaves the request's workgroup empty
/// and uses a [`WorkgroupMembership`] instead: a thread can be in one workgroup only.
///
/// ```
/// use std::time::Duration;
/// use syrp_audio_workgroup::{RealtimeRequest, spawn_audio_worker};
/// let request = RealtimeRequest::for_audio(48_000.0, 256)?;
/// let (worker, grant) = spawn_audio_worker("voices", request, |ctx| {
///     while ctx.wait(None) && !ctx.thread_should_exit() {
///         // ... render this block's voices ...
///     }
/// })?;
/// println!("scheduling: {grant}");
/// worker.notify(); // a block is ready
/// worker.stop(Duration::from_secs(5)).unwrap();
/// # Ok::<(), syrp_audio_workgroup::WorkgroupError>(())
/// ```
#[doc(alias = "startRealtimeThread")]
pub fn spawn_audio_worker<F>(
    name: impl Into<String>,
    request: RealtimeRequest,
    f: F,
) -> Result<(ThreadHandle, SchedulingGrant), WorkgroupError>
where
    F: FnOnce(&ThreadContext) + Send + 'static,
{
    let (tx, rx) = mpsc::sync_channel(1);
    let handle = Thread::builder(name)
        .spawn(move |ctx| match promote_current_thread(&request) {
            Ok(promotion) => {
                let _ = tx.send(Ok(promotion.grant()));
                f(ctx);
            }
            Err(e) => {
                let _ = tx.send(Err(e));
            }
        })
        .map_err(|e| WorkgroupError::SpawnFailed {
            os_error: match e {
                ThreadError::SpawnFailed { os_error, .. } => os_error,
                _ => None,
            },
        })?;
    // The thread always answers; a closed channel would mean that promoting panicked.
    let grant = rx
        .recv()
        .unwrap_or(Err(WorkgroupError::SpawnFailed { os_error: None }))?;
    Ok((handle, grant))
}

struct Shared {
    /// Counts changes of `current`. Written with the lock held.
    generation: AtomicU64,
    current: Mutex<AudioWorkgroup>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, AudioWorkgroup> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Holds the current device's or host's workgroup, and lets worker threads follow it.
///
/// The message thread calls [`set_workgroup`](Self::set_workgroup) when the device changes or
/// the host announces a new workgroup. Each worker holds a [`WorkgroupMembership`] and
/// refreshes it when it wakes, before it starts on a block, so it never leaves or joins in the
/// middle of one. Nothing wakes a worker for the change alone.
///
/// ```
/// use std::time::Duration;
/// use syrp_audio_workgroup::{
///     AudioWorkgroup, AudioWorkgroupContext, RealtimeRequest, spawn_audio_worker,
/// };
/// use syrp_loop_api::ManualLoop;
///
/// let context = AudioWorkgroupContext::new(AudioWorkgroup::default());
/// let subscription = context.subscribe();
/// let request = RealtimeRequest::for_audio(48_000.0, 256)?;
/// let (worker, _) = spawn_audio_worker("mix", request, move |ctx| {
///     let mut membership = subscription.membership();
///     loop {
///         if let Err(e) = membership.refresh() {
///             eprintln!("running outside the workgroup: {e}");
///         }
///         if !ctx.wait(None) || ctx.thread_should_exit() {
///             break;
///         }
///         // ... render ...
///     }
/// })?;
///
/// let device_workgroup = AudioWorkgroup::default(); // from the newly opened device
/// ManualLoop::new().with_token(|mt| context.set_workgroup(mt, device_workgroup));
/// worker.stop(Duration::from_secs(5)).unwrap();
/// # Ok::<(), syrp_audio_workgroup::WorkgroupError>(())
/// ```
#[doc(alias = "audioWorkgroupContextChanged")]
pub struct AudioWorkgroupContext {
    shared: Arc<Shared>,
}

impl AudioWorkgroupContext {
    /// A context that starts with `workgroup`, which may be empty.
    ///
    /// ```
    /// # use syrp_audio_workgroup::{AudioWorkgroup, AudioWorkgroupContext};
    /// let context = AudioWorkgroupContext::new(AudioWorkgroup::default());
    /// # drop(context);
    /// ```
    #[must_use]
    pub fn new(workgroup: AudioWorkgroup) -> Self {
        Self {
            shared: Arc::new(Shared {
                generation: AtomicU64::new(0),
                current: Mutex::new(workgroup),
            }),
        }
    }

    /// Makes `workgroup` current. Workers move to it at their next
    /// [`refresh`](WorkgroupMembership::refresh). Returns whether it differs from the last one;
    /// setting the same one again does nothing.
    ///
    /// ```
    /// # use syrp_audio_workgroup::{AudioWorkgroup, AudioWorkgroupContext};
    /// # use syrp_loop_api::ManualLoop;
    /// let context = AudioWorkgroupContext::new(AudioWorkgroup::default());
    /// ManualLoop::new().with_token(|mt| {
    ///     assert!(!context.set_workgroup(mt, AudioWorkgroup::default()));
    /// });
    /// ```
    pub fn set_workgroup(&self, _: &MessageThread<'_>, workgroup: AudioWorkgroup) -> bool {
        // Dropped at the end, without the lock: that may free the OS object.
        let _previous = {
            let mut current = self.shared.lock();
            if *current == workgroup {
                return false;
            }
            self.shared.generation.fetch_add(1, Ordering::Release);
            std::mem::replace(&mut *current, workgroup)
        };
        true
    }

    /// The current workgroup.
    ///
    /// ```
    /// # use syrp_audio_workgroup::{AudioWorkgroup, AudioWorkgroupContext};
    /// # use syrp_loop_api::ManualLoop;
    /// let context = AudioWorkgroupContext::new(AudioWorkgroup::default());
    /// ManualLoop::new().with_token(|mt| assert!(!context.workgroup(mt).is_valid()));
    /// ```
    #[must_use]
    pub fn workgroup(&self, _: &MessageThread<'_>) -> AudioWorkgroup {
        self.shared.lock().clone()
    }

    /// A link to this context for one or more workers. It may outlive the context, and then
    /// keeps the last workgroup.
    ///
    /// ```
    /// # use syrp_audio_workgroup::{AudioWorkgroup, AudioWorkgroupContext};
    /// let subscription = AudioWorkgroupContext::new(AudioWorkgroup::default()).subscribe();
    /// std::thread::spawn(move || subscription.membership().refresh().unwrap());
    /// ```
    #[must_use]
    pub fn subscribe(&self) -> WorkgroupSubscription {
        WorkgroupSubscription {
            shared: Arc::clone(&self.shared),
        }
    }
}

impl fmt::Debug for AudioWorkgroupContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AudioWorkgroupContext")
            .field("workgroup", &*self.shared.lock())
            .finish()
    }
}

/// Carries an [`AudioWorkgroupContext`]'s news to a worker thread. Send it there and call
/// [`membership`](Self::membership).
///
/// ```
/// use syrp_audio_workgroup::{AudioWorkgroup, AudioWorkgroupContext};
/// let context = AudioWorkgroupContext::new(AudioWorkgroup::default());
/// let (one, two) = (context.subscribe(), context.subscribe());
/// # drop((one, two));
/// ```
#[derive(Clone)]
pub struct WorkgroupSubscription {
    shared: Arc<Shared>,
}

impl WorkgroupSubscription {
    /// The calling thread's membership, which joins nothing until its first
    /// [`refresh`](WorkgroupMembership::refresh).
    ///
    /// ```
    /// # use syrp_audio_workgroup::{AudioWorkgroup, AudioWorkgroupContext};
    /// let context = AudioWorkgroupContext::new(AudioWorkgroup::default());
    /// assert!(!context.subscribe().membership().is_attached());
    /// ```
    #[must_use]
    pub fn membership(&self) -> WorkgroupMembership {
        WorkgroupMembership {
            shared: Arc::clone(&self.shared),
            seen: None,
            token: None,
        }
    }
}

impl fmt::Debug for WorkgroupSubscription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkgroupSubscription")
            .finish_non_exhaustive()
    }
}

/// Keeps one thread in a context's current workgroup. Dropping it leaves. Like a
/// [`WorkgroupToken`], it stays on its thread.
///
/// ```compile_fail,E0277
/// use syrp_audio_workgroup::{AudioWorkgroup, AudioWorkgroupContext};
/// let context = AudioWorkgroupContext::new(AudioWorkgroup::default());
/// let membership = context.subscribe().membership();
/// std::thread::spawn(move || drop(membership)); // memberships are not `Send`
/// ```
pub struct WorkgroupMembership {
    shared: Arc<Shared>,
    /// The generation last acted on; `None` before the first refresh.
    seen: Option<u64>,
    token: Option<WorkgroupToken>,
}

impl WorkgroupMembership {
    /// Moves the thread to the current workgroup if that changed, leaving the old one first.
    /// Returns whether it changed; the first call always counts as a change.
    ///
    /// Without a change this is one atomic load. With one it takes a lock and calls the OS, so
    /// call it where the worker is idle, not inside a callback.
    ///
    /// When joining fails, with one of [`AudioWorkgroup::join`]'s errors, the thread is in no
    /// workgroup, and the next refresh waits for the next change instead of trying again.
    ///
    /// ```
    /// # use syrp_audio_workgroup::{AudioWorkgroup, AudioWorkgroupContext};
    /// let context = AudioWorkgroupContext::new(AudioWorkgroup::default());
    /// let mut membership = context.subscribe().membership();
    /// assert!(membership.refresh()?);
    /// assert!(!membership.refresh()?); // nothing new
    /// # Ok::<(), syrp_audio_workgroup::WorkgroupError>(())
    /// ```
    pub fn refresh(&mut self) -> Result<bool, WorkgroupError> {
        if self.seen == Some(self.shared.generation.load(Ordering::Acquire)) {
            return Ok(false);
        }
        let workgroup = {
            let current = self.shared.lock();
            // Stable while the lock is held.
            self.seen = Some(self.shared.generation.load(Ordering::Acquire));
            current.clone()
        };
        // Leave first: the OS allows one workgroup at a time.
        self.token = None;
        self.token = Some(workgroup.join()?);
        Ok(true)
    }

    /// Whether the thread is in a workgroup through this membership.
    ///
    /// ```
    /// # use syrp_audio_workgroup::{AudioWorkgroup, AudioWorkgroupContext};
    /// let mut m = AudioWorkgroupContext::new(AudioWorkgroup::default()).subscribe().membership();
    /// m.refresh().unwrap();
    /// assert!(!m.is_attached()); // the current workgroup is empty
    /// ```
    #[must_use]
    pub fn is_attached(&self) -> bool {
        self.token.as_ref().is_some_and(WorkgroupToken::is_attached)
    }
}

impl fmt::Debug for WorkgroupMembership {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkgroupMembership")
            .field("attached", &self.is_attached())
            .finish_non_exhaustive()
    }
}
