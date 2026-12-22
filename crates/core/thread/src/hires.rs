// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`HighResolutionTimer`]: a periodic callback on its own high-priority thread.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::{Priority, RealtimeOptions, Thread, ThreadError, ThreadHandle, current_thread_id, os};

/// The shortest interval; shorter requests are raised to it.
const MIN_INTERVAL: Duration = Duration::from_millis(1);

/// How close to a deadline the timer thread switches from an interruptible condition-variable
/// wait (which macOS coalesces and Windows rounds to its ~15.6 ms tick) to the precise
/// platform wait. Longer than one Windows tick, so the coarse wait never overshoots the
/// deadline itself.
const PRECISE_WINDOW: Duration = Duration::from_millis(25);

fn clamp_interval(interval: Duration) -> Duration {
    interval.max(MIN_INTERVAL)
}

/// Absolute-deadline bookkeeping: tick `k` is due at `anchor + k * interval`, so lateness in
/// one tick never shifts the ones after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Schedule {
    interval: Duration,
    /// The next deadline, or `None` once it no longer fits in an `Instant`.
    next: Option<Instant>,
}

impl Schedule {
    /// Starts counting at `anchor`; the first tick is due one interval later.
    pub(crate) fn new(anchor: Instant, interval: Duration) -> Self {
        Self {
            interval,
            next: anchor.checked_add(interval),
        }
    }

    /// When the next tick is due.
    pub(crate) fn next(&self) -> Option<Instant> {
        self.next
    }

    /// Moves to the first deadline after `now`, called once the tick's callback has returned.
    /// Returns how many deadlines were skipped because they had already passed.
    pub(crate) fn advance(&mut self, now: Instant) -> u64 {
        let Some(due) = self.next.and_then(|d| d.checked_add(self.interval)) else {
            self.next = None;
            return 0;
        };
        if due > now {
            self.next = Some(due);
            return 0;
        }
        let step = self.interval.as_nanos();
        let missed = (now - due).as_nanos() / step + 1;
        let jump = missed * step;
        let jump = u64::try_from(jump / 1_000_000_000)
            .ok()
            .map(|secs| Duration::new(secs, (jump % 1_000_000_000) as u32));
        self.next = jump.and_then(|j| due.checked_add(j));
        u64::try_from(missed).unwrap_or(u64::MAX)
    }
}

#[derive(Debug)]
struct State {
    /// Whether ticks should fire (cleared by `stop`, set by `set_interval`).
    running: bool,
    interval: Duration,
    /// Bumped by every `stop` and `set_interval`, so the timer thread re-anchors.
    generation: u64,
    in_callback: bool,
    /// Set when the timer is dropped; the thread returns.
    exit: bool,
    /// Cleared when the timer thread ends, which only happens early if the callback panics.
    alive: bool,
}

#[derive(Debug)]
struct Shared {
    state: Mutex<State>,
    cond: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, guard: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.cond
            .wait(guard)
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until `deadline`, or until `stop`, `set_interval` or drop changes the state.
    /// Returns whether the deadline was reached with nothing changed.
    fn wait_for<'a>(
        &'a self,
        mut st: MutexGuard<'a, State>,
        deadline: Option<Instant>,
        generation: u64,
        sleeper: &mut os::PreciseSleeper,
    ) -> (MutexGuard<'a, State>, bool) {
        loop {
            if st.exit || !st.running || st.generation != generation {
                return (st, false);
            }
            let Some(deadline) = deadline else {
                st = self.wait(st);
                continue;
            };
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return (st, true);
            }
            if left > PRECISE_WINDOW {
                let waited = self.cond.wait_timeout(st, left - PRECISE_WINDOW);
                st = waited.unwrap_or_else(PoisonError::into_inner).0;
            } else {
                drop(st);
                sleeper.sleep_until(deadline);
                st = self.lock();
            }
        }
    }
}

/// Publishes the end of the timer thread, including an unwind out of the callback, so that
/// `stop` never waits for a callback that will not return.
struct AliveGuard(Arc<Shared>);

impl Drop for AliveGuard {
    fn drop(&mut self) {
        let mut st = self.0.lock();
        st.alive = false;
        st.running = false;
        st.in_callback = false;
        self.0.cond.notify_all();
    }
}

fn run<F: FnMut()>(shared: &Arc<Shared>, mut callback: F) {
    let _alive = AliveGuard(Arc::clone(shared));
    let mut sleeper = os::PreciseSleeper::new();
    let mut st = shared.lock();
    loop {
        while !st.exit && !st.running {
            st = shared.wait(st);
        }
        if st.exit {
            return;
        }
        let generation = st.generation;
        let mut schedule = Schedule::new(Instant::now(), st.interval);
        loop {
            let reached;
            (st, reached) = shared.wait_for(st, schedule.next(), generation, &mut sleeper);
            if !reached {
                break;
            }
            st.in_callback = true;
            drop(st);
            callback();
            st = shared.lock();
            st.in_callback = false;
            shared.cond.notify_all();
            if st.generation != generation {
                break;
            }
            schedule.advance(Instant::now());
        }
    }
}

/// Calls a closure periodically on a dedicated high-priority thread, never the message thread.
///
/// Ticks follow absolute deadlines: tick `k` is due at `start + k × interval`, so lateness in
/// one tick does not accumulate. If a callback overruns one or more deadlines, the missed ticks
/// are skipped, not run back to back: the next tick is the first deadline after the callback
/// returns. The callback never overlaps itself. Intervals below 1 ms become 1 ms.
///
/// [`stop`](Self::stop) from another thread returns only after a running callback has
/// returned, and no callback starts after it. `stop` or [`set_interval`](Self::set_interval)
/// from inside the callback takes effect when it returns, without deadlocking, as the JUCE
/// class documentation describes. Dropping the timer stops it and joins its thread (from
/// inside the callback, the thread is told to exit and left to finish on its own). If the
/// callback panics, the thread ends and the timer stays stopped.
///
/// # Platform waits
///
/// The thread waits on a condition variable (so that `stop` and `set_interval` wake it at
/// once) until it is within 25 ms of a deadline, then switches to the platform's precise wait:
///
/// | Platform | Precise wait | Thread scheduling |
/// |---|---|---|
/// | Linux | `clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME)` | highest nice level, `SCHED_FIFO` when permitted |
/// | macOS | `mach_wait_until` on Mach absolute time, which is not coalesced | user-interactive QoS plus the Mach time-constraint policy |
/// | Windows | waitable timer from `CreateWaitableTimerExW(CREATE_WAITABLE_TIMER_HIGH_RESOLUTION)`; on systems older than Windows 10 1803, `timeBeginPeriod(1)` and `Sleep` | `THREAD_PRIORITY_HIGHEST` plus MMCSS "Pro Audio" |
///
/// The realtime request is made once, at start, with the starting interval (capped at
/// 100 ms) as its period; [`set_interval`](Self::set_interval) does not renew it. A refused
/// priority or realtime request leaves the timer running at normal priority. The 25 ms window
/// means that [`stop`](Self::stop) and drop may wait up to 25 ms for a thread that is in its
/// precise wait (Syrp's choice).
///
/// ```
/// use std::sync::Arc;
/// use std::sync::atomic::{AtomicU32, Ordering};
/// use std::time::Duration;
/// use syrp_thread::HighResolutionTimer;
///
/// let ticks = Arc::new(AtomicU32::new(0));
/// let counter = Arc::clone(&ticks);
/// let timer = HighResolutionTimer::start(Duration::from_millis(2), move || {
///     counter.fetch_add(1, Ordering::Relaxed);
/// });
/// while ticks.load(Ordering::Relaxed) < 3 {
///     std::thread::sleep(Duration::from_millis(1));
/// }
/// timer.stop();
/// assert!(!timer.is_running());
/// ```
#[doc(alias = "juce::HighResolutionTimer")]
#[derive(Debug)]
pub struct HighResolutionTimer {
    shared: Arc<Shared>,
    thread: Option<ThreadHandle>,
}

impl HighResolutionTimer {
    /// Starts calling `callback` every `interval` (at least 1 ms), the first time one interval
    /// from now.
    ///
    /// # Panics
    ///
    /// If the OS cannot create the timer thread; [`try_start`](Self::try_start) returns that
    /// error instead.
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use syrp_thread::HighResolutionTimer;
    /// let timer = HighResolutionTimer::start(Duration::from_micros(10), || {});
    /// assert_eq!(timer.interval(), Duration::from_millis(1));
    /// ```
    #[doc(alias = "startTimer")]
    pub fn start(interval: Duration, callback: impl FnMut() + Send + 'static) -> Self {
        match Self::try_start(interval, callback) {
            Ok(timer) => timer,
            Err(e) => panic!("{e}"),
        }
    }

    /// Like [`start`](Self::start), but returns `SYRP-THREAD-0002` if the OS cannot create
    /// the timer thread.
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use syrp_thread::HighResolutionTimer;
    /// let timer = HighResolutionTimer::try_start(Duration::from_millis(5), || {}).unwrap();
    /// assert!(timer.is_running());
    /// ```
    pub fn try_start(
        interval: Duration,
        callback: impl FnMut() + Send + 'static,
    ) -> Result<Self, ThreadError> {
        let interval = clamp_interval(interval);
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                running: true,
                interval,
                generation: 0,
                in_callback: false,
                exit: false,
                alive: true,
            }),
            cond: Condvar::new(),
        });
        let period = interval.min(Duration::from_millis(100));
        let realtime = RealtimeOptions::new()
            .with_priority(8)
            .with_processing_period(period)
            .with_expected_work_time(period / 10);
        let body = Arc::clone(&shared);
        let thread = Thread::builder("syrp-hrtimer")
            .priority(Priority::Highest)
            .realtime(realtime)
            .drop_timeout(Duration::MAX)
            .spawn(move |_| run(&body, callback))?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    fn on_timer_thread(&self) -> bool {
        self.thread
            .as_ref()
            .is_some_and(|t| t.id() == current_thread_id())
    }

    /// Stops the ticks. From another thread, returns only once a running callback has
    /// returned; no callback starts afterwards. From inside the callback, returns at once and
    /// takes effect when the callback returns. Restart with [`set_interval`](Self::set_interval).
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use syrp_thread::HighResolutionTimer;
    /// let timer = HighResolutionTimer::start(Duration::from_millis(1), || {});
    /// timer.stop();
    /// timer.stop(); // stopping twice is harmless
    /// assert!(!timer.is_running());
    /// ```
    #[doc(alias = "stopTimer")]
    pub fn stop(&self) {
        let mut st = self.shared.lock();
        if st.running {
            st.running = false;
            st.generation = st.generation.wrapping_add(1);
            self.shared.cond.notify_all();
        }
        if !self.on_timer_thread() {
            while st.in_callback {
                st = self.shared.wait(st);
            }
        }
    }

    /// Whether ticks are firing: started and not stopped (nor ended by a panicking callback).
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use syrp_thread::HighResolutionTimer;
    /// let timer = HighResolutionTimer::start(Duration::from_millis(50), || {});
    /// assert!(timer.is_running());
    /// ```
    #[doc(alias = "isTimerRunning")]
    #[must_use]
    pub fn is_running(&self) -> bool {
        let st = self.shared.lock();
        st.running && st.alive
    }

    /// The current interval, after raising values below 1 ms.
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use syrp_thread::HighResolutionTimer;
    /// let timer = HighResolutionTimer::start(Duration::from_millis(20), || {});
    /// assert_eq!(timer.interval(), Duration::from_millis(20));
    /// ```
    #[doc(alias = "getTimerInterval")]
    #[must_use]
    pub fn interval(&self) -> Duration {
        self.shared.lock().interval
    }

    /// Sets a new interval (at least 1 ms) and restarts the ticks from now, like JUCE's
    /// `startTimer` on a running timer: the next tick is one new interval after this call, or
    /// after the current callback returns when called from inside it. A stopped timer starts
    /// again. It does not wait for a running callback.
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use syrp_thread::HighResolutionTimer;
    /// let timer = HighResolutionTimer::start(Duration::from_millis(5), || {});
    /// timer.stop();
    /// timer.set_interval(Duration::from_millis(10));
    /// assert!(timer.is_running());
    /// assert_eq!(timer.interval(), Duration::from_millis(10));
    /// ```
    #[doc(alias = "startTimer")]
    pub fn set_interval(&self, interval: Duration) {
        let mut st = self.shared.lock();
        st.interval = clamp_interval(interval);
        st.running = true;
        st.generation = st.generation.wrapping_add(1);
        self.shared.cond.notify_all();
    }
}

impl Drop for HighResolutionTimer {
    fn drop(&mut self) {
        self.shared.lock().exit = true;
        self.shared.cond.notify_all();
        if let Some(thread) = self.thread.take() {
            if thread.id() == current_thread_id() {
                thread.detach();
            } else {
                drop(thread);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn b1_schedule_deadlines_are_absolute() {
        let t0 = Instant::now();
        let mut s = Schedule::new(t0, 10 * MS);
        assert_eq!(s.next(), Some(t0 + 10 * MS));
        // Each callback ends a little late, but not past the next deadline.
        for k in 1..=1000u32 {
            let now = t0 + 10 * MS * k + Duration::from_micros(u64::from(k % 7) * 900);
            assert_eq!(s.advance(now), 0);
            assert_eq!(s.next(), Some(t0 + 10 * MS * (k + 1)));
        }
    }

    #[test]
    fn b1_schedule_skips_missed_ticks() {
        let t0 = Instant::now();
        let mut s = Schedule::new(t0, 10 * MS);
        // The first callback (due at 10 ms) runs until 47 ms: deadlines 20, 30 and 40 passed.
        assert_eq!(s.advance(t0 + 47 * MS), 3);
        assert_eq!(s.next(), Some(t0 + 50 * MS));
        // Ending exactly on a deadline skips it too: the next tick must lie in the future.
        assert_eq!(s.advance(t0 + 60 * MS), 1);
        assert_eq!(s.next(), Some(t0 + 70 * MS));
        assert_eq!(s.advance(t0 + 70 * MS + Duration::from_micros(1)), 0);
        assert_eq!(s.next(), Some(t0 + 80 * MS));
    }

    #[test]
    fn b1_schedule_saturates_instead_of_overflowing() {
        let t0 = Instant::now();
        let mut s = Schedule::new(t0, Duration::MAX);
        assert_eq!(s.next(), None);
        assert_eq!(s.advance(t0), 0);
        assert_eq!(s.next(), None);
    }

    #[test]
    fn b1_intervals_are_clamped() {
        assert_eq!(clamp_interval(Duration::ZERO), MS);
        assert_eq!(clamp_interval(Duration::from_micros(999)), MS);
        assert_eq!(clamp_interval(3 * MS), 3 * MS);
    }
}
