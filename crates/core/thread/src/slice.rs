// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`TimeSliceThread`]: one background thread sharing its time among [`TimeSliceClient`]s.

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::{Priority, Thread, ThreadError, ThreadHandle, current_thread_id};

/// What a [`TimeSliceClient`] wants after one call to
/// [`use_time_slice`](TimeSliceClient::use_time_slice).
///
/// JUCE's `useTimeSlice` returns an integer number of milliseconds instead. Its documented
/// meanings map as follows: zero (call again as soon as possible, after any other client that
/// is due) is [`Again`](Self::Again); a positive count is [`After`](Self::After) with that many
/// milliseconds; a negative value (take the client off the thread's list) is
/// [`Done`](Self::Done). Because a Syrp thread owns its clients, `Done` also drops the client.
///
/// ```
/// use std::time::Duration;
/// use syrp_thread::Slice;
/// let next = Slice::After(Duration::from_millis(20));
/// assert_ne!(next, Slice::Again);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Slice {
    /// Call again as soon as possible, after any other client whose time has come.
    Again,
    /// Call again once this much time has passed.
    After(Duration),
    /// Never call again: the thread removes and drops the client.
    Done,
}

/// Work that a [`TimeSliceThread`] calls repeatedly, in short slices.
///
/// ```
/// use std::time::Duration;
/// use syrp_thread::{Slice, TimeSliceClient};
/// struct Reader { blocks_left: u32 }
/// impl TimeSliceClient for Reader {
///     fn use_time_slice(&mut self) -> Slice {
///         self.blocks_left -= 1; // read one block
///         if self.blocks_left == 0 { Slice::Done } else { Slice::After(Duration::from_millis(5)) }
///     }
/// }
/// ```
#[doc(alias = "juce::TimeSliceClient")]
pub trait TimeSliceClient {
    /// Does a short piece of work and says when to be called next. Keep it brief: every other
    /// client of the thread waits while it runs.
    #[doc(alias = "useTimeSlice")]
    fn use_time_slice(&mut self) -> Slice;
}

/// A client as the thread stores it.
pub type BoxedClient = Box<dyn TimeSliceClient + Send>;

/// Names a client added to a [`TimeSliceThread`]. Ids are never reused by one thread.
///
/// ```
/// use std::time::Duration;
/// use syrp_thread::{Slice, TimeSliceThread};
/// let thread = TimeSliceThread::new("io");
/// let a = thread.add_client(Box::new(|| Slice::Done), Duration::ZERO);
/// let b = thread.add_client(Box::new(|| Slice::Done), Duration::ZERO);
/// assert_ne!(a, b);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClientId(u64);

/// Closures are clients: `|| Slice::Done` runs once.
impl<F: FnMut() -> Slice> TimeSliceClient for F {
    fn use_time_slice(&mut self) -> Slice {
        self()
    }
}

struct Entry {
    id: ClientId,
    /// `None` while the client runs (the worker holds it) and once it was handed back.
    client: Option<BoxedClient>,
    /// When the client is next due; `None` means never (the delay overflowed).
    due: Option<Instant>,
    /// Tie-break among equal due times: add order, or below every other after `move_to_front`.
    rank: i64,
    /// Set by `remove_client` on a running client; the worker hands it back in `returned`.
    removed: bool,
    returned: Option<Option<BoxedClient>>,
}

impl Entry {
    fn key(&self) -> (bool, Option<Instant>, i64) {
        (self.due.is_none(), self.due, self.rank)
    }
}

struct State {
    entries: Vec<Entry>,
    next_id: u64,
    next_rank: i64,
    front_rank: i64,
    /// Bumped by `stop` and drop. A worker runs only while this equals the value it started
    /// with, so a worker left behind by a timed-out stop never runs beside a newer one.
    epoch: u64,
}

type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

struct Shared {
    state: Mutex<State>,
    cond: Condvar,
    clock: Clock,
    /// Longest single wait. Unbounded with the real clock; short with an injected one, whose
    /// time can move without anyone notifying the worker.
    max_wait: Option<Duration>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(
        &self,
        st: MutexGuard<'a, State>,
        timeout: Option<Duration>,
    ) -> MutexGuard<'a, State> {
        match timeout.into_iter().chain(self.max_wait).min() {
            None => self.cond.wait(st).unwrap_or_else(PoisonError::into_inner),
            Some(t) => {
                let waited = self.cond.wait_timeout(st, t);
                waited.unwrap_or_else(PoisonError::into_inner).0
            }
        }
    }

    fn due_after(&self, delay: Duration) -> Option<Instant> {
        (self.clock)().checked_add(delay)
    }
}

/// The worker loop: run the due client with the earliest time (ties by rank), else sleep.
fn run(shared: &Shared, epoch: u64) {
    let mut st = shared.lock();
    while st.epoch == epoch {
        let now = (shared.clock)();
        let next = st
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.client.is_some())
            .min_by_key(|(_, e)| e.key())
            .map(|(i, e)| (i, e.due));
        let index = match next {
            None | Some((_, None)) => {
                st = shared.wait(st, None);
                continue;
            }
            Some((_, Some(due))) if due > now => {
                st = shared.wait(st, Some(due - now));
                continue;
            }
            Some((i, Some(_))) => i,
        };
        let id = st.entries[index].id;
        let Some(mut client) = st.entries[index].client.take() else {
            continue;
        };
        drop(st);
        // A panicking client is treated as finished and dropped.
        let slice =
            catch_unwind(AssertUnwindSafe(|| client.use_time_slice())).unwrap_or(Slice::Done);
        let mut discard = None;
        st = shared.lock();
        if let Some(pos) = st.entries.iter().position(|e| e.id == id) {
            let entry = &mut st.entries[pos];
            if entry.removed {
                let back = (slice != Slice::Done).then_some(client);
                entry.returned = Some(back);
                shared.cond.notify_all();
            } else {
                match slice {
                    Slice::Done => discard = Some((st.entries.remove(pos), client)),
                    Slice::Again => {
                        entry.due = Some((shared.clock)());
                        entry.client = Some(client);
                    }
                    Slice::After(delay) => {
                        entry.due = shared.due_after(delay);
                        entry.client = Some(client);
                    }
                }
                // A newer worker (after a timed-out stop) may be waiting for this client.
                shared.cond.notify_all();
            }
        }
        if discard.is_some() {
            drop(st);
            drop(discard);
            st = shared.lock();
        }
    }
}

/// One background thread that shares its time among clients, such as the readers behind a
/// buffering audio source or thumbnail builders.
///
/// Each turn, the thread calls the client whose due time is earliest among those whose time
/// has come; equal due times go in the order the clients were added. A client says when it
/// wants its next turn through [`Slice`]. While no client is due the thread sleeps, and
/// [`add_client`](Self::add_client) and [`move_to_front`](Self::move_to_front) wake it. A
/// client that returns [`Slice::Done`], or panics, is removed and dropped.
///
/// Clients stay registered across [`stop`](Self::stop) and [`start`](Self::start), and may be
/// added before the thread starts. Every method may be called from inside a client, with the
/// exceptions noted on [`remove_client`](Self::remove_client) and [`stop`](Self::stop).
/// Dropping the thread stops it, waiting up to [`DEFAULT_DROP_TIMEOUT`](crate::DEFAULT_DROP_TIMEOUT)
/// for the running slice, then drops the clients.
///
/// ```
/// use std::sync::mpsc;
/// use std::time::Duration;
/// use syrp_thread::{Priority, Slice, TimeSliceThread};
///
/// let thread = TimeSliceThread::new("readers");
/// thread.start(Priority::Low).unwrap();
/// let (tx, rx) = mpsc::channel();
/// let mut blocks = 3;
/// thread.add_client(Box::new(move || {
///     blocks -= 1;
///     tx.send(blocks).unwrap();
///     if blocks == 0 { Slice::Done } else { Slice::Again }
/// }), Duration::ZERO);
/// assert_eq!(rx.iter().take(3).collect::<Vec<_>>(), [2, 1, 0]);
/// thread.stop(Duration::from_secs(5)).unwrap();
/// ```
#[doc(alias = "juce::TimeSliceThread")]
pub struct TimeSliceThread {
    name: String,
    shared: Arc<Shared>,
    thread: Mutex<Option<ThreadHandle>>,
}

impl fmt::Debug for TimeSliceThread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TimeSliceThread")
            .field("name", &self.name)
            .field("num_clients", &self.num_clients())
            .field("running", &self.is_running())
            .finish_non_exhaustive()
    }
}

impl TimeSliceThread {
    /// Makes a thread called `name` with no clients. Nothing runs until [`start`](Self::start).
    ///
    /// ```
    /// let thread = syrp_thread::TimeSliceThread::new("thumbnails");
    /// assert_eq!(thread.num_clients(), 0);
    /// assert!(!thread.is_running());
    /// ```
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self::build(name.into(), Arc::new(Instant::now), None)
    }

    /// Like [`new`](Self::new), but due times come from `clock`, so tests can freeze or step
    /// time. With an injected clock the thread re-reads it at least every millisecond. Not part
    /// of the stable API.
    ///
    /// ```
    /// use std::time::Instant;
    /// let t0 = Instant::now();
    /// let thread = syrp_thread::TimeSliceThread::with_clock("test", move || t0);
    /// # drop(thread);
    /// ```
    #[doc(hidden)]
    #[must_use]
    pub fn with_clock(
        name: impl Into<String>,
        clock: impl Fn() -> Instant + Send + Sync + 'static,
    ) -> Self {
        Self::build(name.into(), Arc::new(clock), Some(Duration::from_millis(1)))
    }

    fn build(name: String, clock: Clock, max_wait: Option<Duration>) -> Self {
        let state = State {
            entries: Vec::new(),
            next_id: 0,
            next_rank: 0,
            front_rank: 0,
            epoch: 0,
        };
        Self {
            name,
            shared: Arc::new(Shared {
                state: Mutex::new(state),
                cond: Condvar::new(),
                clock,
                max_wait,
            }),
            thread: Mutex::new(None),
        }
    }

    fn handle(&self) -> MutexGuard<'_, Option<ThreadHandle>> {
        self.thread.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Tells the current worker, if any, to exit after its slice.
    fn end_epoch(&self) {
        let mut st = self.shared.lock();
        st.epoch = st.epoch.wrapping_add(1);
        self.shared.cond.notify_all();
    }

    fn on_worker(&self) -> bool {
        self.handle()
            .as_ref()
            .is_some_and(|t| t.id() == current_thread_id())
    }

    /// Starts the thread at `priority` (a refused priority is ignored, as with
    /// [`ThreadBuilder::priority`](crate::ThreadBuilder::priority)). Does nothing if it is
    /// already running. Returns `SYRP-THREAD-0002` if the OS cannot create the thread.
    ///
    /// ```
    /// # use syrp_thread::{Priority, TimeSliceThread};
    /// let thread = TimeSliceThread::new("bg");
    /// thread.start(Priority::Normal).unwrap();
    /// assert!(thread.is_running());
    /// ```
    #[doc(alias = "startThread")]
    pub fn start(&self, priority: Priority) -> Result<(), ThreadError> {
        let mut handle = self.handle();
        if handle.as_ref().is_some_and(ThreadHandle::is_running) {
            return Ok(());
        }
        let epoch = self.shared.lock().epoch;
        let shared = Arc::clone(&self.shared);
        *handle = Some(
            Thread::builder(self.name.clone())
                .priority(priority)
                .spawn(move |_| run(&shared, epoch))?,
        );
        Ok(())
    }

    /// Whether the thread is running.
    ///
    /// ```
    /// # use syrp_thread::TimeSliceThread;
    /// assert!(!TimeSliceThread::new("idle").is_running());
    /// ```
    #[doc(alias = "isThreadRunning")]
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.handle().as_ref().is_some_and(ThreadHandle::is_running)
    }

    /// Asks the thread to exit and waits up to `timeout` for the running slice to return.
    /// Clients stay registered. On timeout returns `SYRP-THREAD-0001` and leaves the thread to
    /// finish its slice on its own; it calls no further clients. Called from inside a client,
    /// it returns at once and the thread exits after that slice. Stopping a thread that is not
    /// running does nothing.
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use syrp_thread::{Priority, TimeSliceThread};
    /// let thread = TimeSliceThread::new("bg");
    /// thread.start(Priority::Normal).unwrap();
    /// thread.stop(Duration::from_secs(5)).unwrap();
    /// assert!(!thread.is_running());
    /// ```
    #[doc(alias = "stopThread")]
    pub fn stop(&self, timeout: Duration) -> Result<(), ThreadError> {
        let Some(handle) = self.handle().take() else {
            return Ok(());
        };
        self.end_epoch();
        if handle.id() == current_thread_id() {
            handle.detach();
            return Ok(());
        }
        handle.stop(timeout).map(drop)
    }

    /// Adds `client`, first due after `delay` (zero for as soon as possible), and wakes the
    /// thread.
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use syrp_thread::{Slice, TimeSliceThread};
    /// let thread = TimeSliceThread::new("bg");
    /// let id = thread.add_client(Box::new(|| Slice::Again), Duration::from_millis(10));
    /// assert_eq!(thread.client_ids(), [id]);
    /// ```
    #[doc(alias = "addTimeSliceClient")]
    pub fn add_client(&self, client: BoxedClient, delay: Duration) -> ClientId {
        let due = self.shared.due_after(delay);
        let mut st = self.shared.lock();
        let id = ClientId(st.next_id);
        st.next_id += 1;
        let rank = st.next_rank;
        st.next_rank += 1;
        st.entries.push(Entry {
            id,
            client: Some(client),
            due,
            rank,
            removed: false,
            returned: None,
        });
        self.shared.cond.notify_all();
        id
    }

    /// Removes a client and hands it back. When this returns, the client is not running and
    /// will not be called again: if it was in the middle of a slice, this waits for the slice
    /// to return. Returns `None` for an unknown id, and when the slice being waited for
    /// returned [`Slice::Done`] or panicked (the client is then dropped). Called from inside a
    /// client on that same client, it returns `None` at once and the client is dropped when
    /// its slice returns.
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use syrp_thread::{Slice, TimeSliceThread};
    /// let thread = TimeSliceThread::new("bg");
    /// let id = thread.add_client(Box::new(|| Slice::Again), Duration::ZERO);
    /// assert!(thread.remove_client(id).is_some());
    /// assert!(thread.remove_client(id).is_none());
    /// ```
    #[doc(alias = "removeTimeSliceClient")]
    pub fn remove_client(&self, id: ClientId) -> Option<BoxedClient> {
        let on_worker = self.on_worker();
        let mut st = self.shared.lock();
        let pos = st.entries.iter().position(|e| e.id == id && !e.removed)?;
        if st.entries[pos].client.is_some() {
            return st.entries.remove(pos).client;
        }
        st.entries[pos].removed = true;
        if on_worker {
            // The worker is inside this very client's slice; it drops the client afterwards.
            let entry = st.entries.remove(pos);
            drop(st);
            drop(entry);
            return None;
        }
        loop {
            let pos = st.entries.iter().position(|e| e.id == id)?;
            if let Some(back) = st.entries[pos].returned.take() {
                st.entries.remove(pos);
                return back;
            }
            st = self.shared.wait(st, None);
        }
    }

    /// Makes a waiting client due now and puts it ahead of every other due client, then wakes
    /// the thread. Returns whether the id names a registered client. A client in the middle of
    /// its slice is unaffected.
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use syrp_thread::{Slice, TimeSliceThread};
    /// let thread = TimeSliceThread::new("bg");
    /// let id = thread.add_client(Box::new(|| Slice::Done), Duration::from_secs(60));
    /// assert!(thread.move_to_front(id));
    /// ```
    #[doc(alias = "moveToFrontOfQueue")]
    pub fn move_to_front(&self, id: ClientId) -> bool {
        let now = (self.shared.clock)();
        let mut st = self.shared.lock();
        st.front_rank -= 1;
        let rank = st.front_rank;
        let Some(entry) = st.entries.iter_mut().find(|e| e.id == id && !e.removed) else {
            return false;
        };
        if entry.client.is_some() {
            entry.due = Some(now);
            entry.rank = rank;
            self.shared.cond.notify_all();
        }
        true
    }

    /// How many clients are registered, including one in the middle of its slice.
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use syrp_thread::{Slice, TimeSliceThread};
    /// let thread = TimeSliceThread::new("bg");
    /// thread.add_client(Box::new(|| Slice::Done), Duration::ZERO);
    /// assert_eq!(thread.num_clients(), 1);
    /// ```
    #[doc(alias = "getNumClients")]
    #[must_use]
    pub fn num_clients(&self) -> usize {
        self.shared
            .lock()
            .entries
            .iter()
            .filter(|e| !e.removed)
            .count()
    }

    /// The registered clients' ids, in the order they were added.
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use syrp_thread::{Slice, TimeSliceThread};
    /// let thread = TimeSliceThread::new("bg");
    /// let a = thread.add_client(Box::new(|| Slice::Done), Duration::ZERO);
    /// let b = thread.add_client(Box::new(|| Slice::Done), Duration::ZERO);
    /// assert_eq!(thread.client_ids(), [a, b]);
    /// ```
    #[doc(alias = "getClient")]
    #[must_use]
    pub fn client_ids(&self) -> Vec<ClientId> {
        let st = self.shared.lock();
        st.entries
            .iter()
            .filter(|e| !e.removed)
            .map(|e| e.id)
            .collect()
    }
}

impl Drop for TimeSliceThread {
    fn drop(&mut self) {
        let handle = self.handle().take();
        self.end_epoch();
        if let Some(handle) = handle {
            if handle.id() == current_thread_id() {
                handle.detach();
            } else {
                drop(handle);
            }
        }
    }
}
