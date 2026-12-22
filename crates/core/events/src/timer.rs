// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `Timer`, `TimedCallback`, `call_after_delay` and `MultiTimer` (B1, B2): owned, restartable
//! timers built on the contract's `MessageLoop::timer` guards, so they behave the same on every
//! loop.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use syrp_loop_api::{MessageLoop, MessageThread, TimerGuard};

/// A callback slot that is emptied while the callback runs, so the owner can be stopped,
/// restarted or dropped from inside it without a `RefCell` borrow held.
struct Slot<F: ?Sized>(RefCell<Option<Box<F>>>);

impl<F: ?Sized> Slot<F> {
    fn new(f: Box<F>) -> Self {
        Slot(RefCell::new(Some(f)))
    }

    /// Runs `call` with the callback taken out; a re-entrant firing finds the slot empty and
    /// does nothing.
    fn run(&self, call: impl FnOnce(&mut F)) {
        let Some(mut f) = self.0.borrow_mut().take() else {
            return;
        };
        call(&mut f);
        let mut slot = self.0.borrow_mut();
        if slot.is_none() {
            *slot = Some(f);
        }
    }
}

type TimerCallback = dyn FnMut(&MessageThread<'_>);

struct TimerInner {
    callback: Slot<TimerCallback>,
    running: RefCell<Option<(Duration, TimerGuard)>>,
}

/// An owned, restartable timer that calls its callback on the message thread every interval
/// while it runs (JUCE's `Timer`).
///
/// The timer works on any [`MessageLoop`]: [`start`](Timer::start) registers it with the loop
/// passed in. Restarting a running timer starts a new phase from now; an interval of zero
/// stops it; [`stop`](Timer::stop) inside the callback means no further call; dropping the
/// timer stops it. The timer is `!Send` and lives on the message thread.
///
/// The callback does not receive the timer. To stop or restart it from inside its own
/// callback, keep it in an [`Rc`] and capture a [`Weak`] (see [`Rc::new_cyclic`]):
/// ```
/// use std::rc::Rc;
/// use std::time::Duration;
/// use syrp_events::Timer;
/// use syrp_loop_api::ManualLoop;
/// let lp = ManualLoop::new();
/// let timer = Rc::new_cyclic(|me: &std::rc::Weak<Timer>| {
///     let me = me.clone();
///     Timer::new(move |mt| me.upgrade().unwrap().stop(mt))
/// });
/// lp.with_token(|mt| timer.start(&lp, mt, Duration::from_millis(10)));
/// assert_eq!(lp.advance(Duration::from_millis(100)), 1);
/// assert!(!timer.is_running());
/// ```
#[doc(alias = "juce::Timer")]
pub struct Timer {
    inner: Rc<TimerInner>,
}

/// JUCE's `TimedCallback`: a [`Timer`] over a closure, which every Syrp timer already is.
/// ```
/// use std::time::Duration;
/// use syrp_events::TimedCallback;
/// use syrp_loop_api::ManualLoop;
/// let lp = ManualLoop::new();
/// let t = TimedCallback::new(|_mt| println!("tick"));
/// lp.with_token(|mt| t.start(&lp, mt, Duration::from_millis(5)));
/// assert_eq!(lp.advance(Duration::from_millis(20)), 4);
/// ```
#[doc(alias = "juce::TimedCallback")]
pub type TimedCallback = Timer;

impl Timer {
    /// A stopped timer that will call `callback` on each firing.
    /// ```
    /// let t = syrp_events::Timer::new(|_mt| {});
    /// assert!(!t.is_running());
    /// ```
    pub fn new(callback: impl FnMut(&MessageThread<'_>) + 'static) -> Self {
        Timer {
            inner: Rc::new(TimerInner {
                callback: Slot::new(Box::new(callback)),
                running: RefCell::new(None),
            }),
        }
    }

    /// Starts the timer on `lp`, first firing one `interval` from now. A running timer is
    /// restarted with a new phase; a zero `interval` stops it. Intervals under 1 ms run at the
    /// loop's minimum period (1 ms on Syrp's loops).
    /// ```
    /// # use std::time::Duration; use syrp_events::Timer; use syrp_loop_api::ManualLoop;
    /// let lp = ManualLoop::new();
    /// let t = Timer::new(|_mt| {});
    /// lp.with_token(|mt| t.start(&lp, mt, Duration::from_millis(30)));
    /// assert_eq!(t.interval(), Some(Duration::from_millis(30)));
    /// ```
    #[doc(alias = "startTimer")]
    pub fn start(&self, lp: &dyn MessageLoop, mt: &MessageThread<'_>, interval: Duration) {
        if interval.is_zero() {
            return self.stop(mt);
        }
        let weak = Rc::downgrade(&self.inner);
        let guard = lp.timer(interval, Box::new(move |mt| fire(&weak, mt)));
        // The old guard drops after the borrow ends: dropping it may re-enter the loop.
        let old = self.inner.running.replace(Some((interval, guard)));
        drop(old);
    }

    /// Starts the timer at `hz` firings per second (interval `1 s / hz`); `0` stops it.
    /// ```
    /// # use std::time::Duration; use syrp_events::Timer; use syrp_loop_api::ManualLoop;
    /// let lp = ManualLoop::new();
    /// let t = Timer::new(|_mt| {});
    /// lp.with_token(|mt| t.start_hz(&lp, mt, 50));
    /// assert_eq!(t.interval(), Some(Duration::from_millis(20)));
    /// ```
    #[doc(alias = "startTimerHz")]
    pub fn start_hz(&self, lp: &dyn MessageLoop, mt: &MessageThread<'_>, hz: u32) {
        match hz {
            0 => self.stop(mt),
            hz => self.start(lp, mt, Duration::from_secs(1) / hz),
        }
    }

    /// Stops the timer. Called from inside the callback, there is no further call.
    /// ```
    /// # use std::time::Duration; use syrp_events::Timer; use syrp_loop_api::ManualLoop;
    /// let lp = ManualLoop::new();
    /// let t = Timer::new(|_mt| unreachable!());
    /// lp.with_token(|mt| { t.start(&lp, mt, Duration::from_millis(5)); t.stop(mt) });
    /// assert_eq!(lp.advance(Duration::from_millis(50)), 0);
    /// ```
    #[doc(alias = "stopTimer")]
    pub fn stop(&self, _mt: &MessageThread<'_>) {
        let old = self.inner.running.take();
        drop(old);
    }

    /// Whether the timer is running.
    /// ```
    /// assert!(!syrp_events::Timer::new(|_mt| {}).is_running());
    /// ```
    #[doc(alias = "isTimerRunning")]
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.inner.running.borrow().is_some()
    }

    /// The interval the timer was last started with, or `None` while it is stopped (JUCE
    /// reports 0).
    /// ```
    /// assert_eq!(syrp_events::Timer::new(|_mt| {}).interval(), None);
    /// ```
    #[doc(alias = "getTimerInterval")]
    #[must_use]
    pub fn interval(&self) -> Option<Duration> {
        self.inner.running.borrow().as_ref().map(|(i, _)| *i)
    }
}

/// One firing: holds a strong reference for the call, so the timer may be dropped inside it.
fn fire(weak: &Weak<TimerInner>, mt: &MessageThread<'_>) {
    if let Some(inner) = weak.upgrade() {
        inner.callback.run(|f| f(mt));
    }
}

/// Calls `f` once, `delay` from now, on the message thread (JUCE's `Timer::callAfterDelay`).
///
/// Unlike JUCE's, the call is cancellable: dropping the returned guard before it fires
/// cancels it, so keep the guard alive until then.
/// ```
/// use std::time::Duration;
/// use syrp_events::call_after_delay;
/// use syrp_loop_api::ManualLoop;
/// let lp = ManualLoop::new();
/// let _once = lp.with_token(|mt| call_after_delay(&lp, mt, Duration::from_millis(5), |_| {}));
/// assert_eq!(lp.advance(Duration::from_millis(50)), 1);
/// ```
#[doc(alias = "callAfterDelay")]
#[must_use = "dropping the guard cancels the call"]
pub fn call_after_delay(
    lp: &dyn MessageLoop,
    _mt: &MessageThread<'_>,
    delay: Duration,
    f: impl FnOnce(&MessageThread<'_>) + 'static,
) -> TimerGuard {
    let slot: Rc<RefCell<Option<TimerGuard>>> = Rc::default();
    let (inner_slot, mut f) = (slot.clone(), Some(f));
    let guard = lp.timer(
        delay,
        Box::new(move |mt| {
            if let Some(f) = f.take() {
                f(mt);
            }
            let done = inner_slot.borrow_mut().take();
            drop(done);
        }),
    );
    *slot.borrow_mut() = Some(guard);
    TimerGuard::new(move || {
        let pending = slot.borrow_mut().take();
        drop(pending);
    })
}

type MultiCallback = dyn FnMut(&MessageThread<'_>, i32);

struct MultiInner {
    callback: Slot<MultiCallback>,
    timers: RefCell<Vec<(i32, Duration, TimerGuard)>>,
}

/// Several timers keyed by an `i32` id, sharing one callback that receives the id (JUCE's
/// `MultiTimer`).
///
/// Ids are independent; starting a running id restarts it with a new phase. Ids due at the
/// same time fire in the order they were (re)started, as the loop contract orders timers.
/// Dropping the `MultiTimer` stops them all. A firing that happens while the callback is
/// already running (a nested loop pass inside it) is skipped.
/// ```
/// use std::time::Duration;
/// use syrp_events::MultiTimer;
/// use syrp_loop_api::ManualLoop;
/// let lp = ManualLoop::new();
/// let timers = MultiTimer::new(|_mt, id| println!("timer {id}"));
/// lp.with_token(|mt| {
///     timers.start(&lp, mt, 1, Duration::from_millis(10));
///     timers.start(&lp, mt, 2, Duration::from_millis(25));
/// });
/// assert_eq!(lp.advance(Duration::from_millis(50)), 7);
/// ```
#[doc(alias = "juce::MultiTimer")]
pub struct MultiTimer {
    inner: Rc<MultiInner>,
}

impl MultiTimer {
    /// A `MultiTimer` with no running ids.
    /// ```
    /// let t = syrp_events::MultiTimer::new(|_mt, _id| {});
    /// assert!(!t.is_running(1));
    /// ```
    pub fn new(callback: impl FnMut(&MessageThread<'_>, i32) + 'static) -> Self {
        MultiTimer {
            inner: Rc::new(MultiInner {
                callback: Slot::new(Box::new(callback)),
                timers: RefCell::new(Vec::new()),
            }),
        }
    }

    /// Starts (or restarts) timer `id` on `lp` with `interval`; a zero interval stops it.
    /// ```
    /// # use std::time::Duration; use syrp_events::MultiTimer; use syrp_loop_api::ManualLoop;
    /// let lp = ManualLoop::new();
    /// let t = MultiTimer::new(|_mt, _id| {});
    /// lp.with_token(|mt| t.start(&lp, mt, 3, Duration::from_millis(15)));
    /// assert_eq!(t.interval(3), Some(Duration::from_millis(15)));
    /// ```
    #[doc(alias = "startTimer")]
    pub fn start(&self, lp: &dyn MessageLoop, mt: &MessageThread<'_>, id: i32, interval: Duration) {
        if interval.is_zero() {
            return self.stop(mt, id);
        }
        let weak = Rc::downgrade(&self.inner);
        let guard = lp.timer(
            interval,
            Box::new(move |mt| {
                if let Some(inner) = weak.upgrade() {
                    inner.callback.run(|f| f(mt, id));
                }
            }),
        );
        let old = {
            let mut timers = self.inner.timers.borrow_mut();
            match timers.iter_mut().find(|(i, ..)| *i == id) {
                Some(entry) => Some(std::mem::replace(entry, (id, interval, guard))),
                None => {
                    timers.push((id, interval, guard));
                    None
                }
            }
        };
        drop(old);
    }

    /// Stops timer `id`; inside the callback, `id` gets no further call. Unknown ids are ignored.
    /// ```
    /// # use std::time::Duration; use syrp_events::MultiTimer; use syrp_loop_api::ManualLoop;
    /// let lp = ManualLoop::new();
    /// let t = MultiTimer::new(|_mt, _id| {});
    /// lp.with_token(|mt| { t.start(&lp, mt, 1, Duration::from_millis(5)); t.stop(mt, 1) });
    /// assert!(!t.is_running(1));
    /// ```
    #[doc(alias = "stopTimer")]
    pub fn stop(&self, _mt: &MessageThread<'_>, id: i32) {
        let old = {
            let mut timers = self.inner.timers.borrow_mut();
            let index = timers.iter().position(|(i, ..)| *i == id);
            index.map(|i| timers.remove(i))
        };
        drop(old);
    }

    /// Stops every timer.
    /// ```
    /// # use std::time::Duration; use syrp_events::MultiTimer; use syrp_loop_api::ManualLoop;
    /// let lp = ManualLoop::new();
    /// let t = MultiTimer::new(|_mt, _id| {});
    /// lp.with_token(|mt| { t.start(&lp, mt, 1, Duration::from_millis(5)); t.stop_all(mt) });
    /// assert_eq!(lp.advance(Duration::from_millis(50)), 0);
    /// ```
    pub fn stop_all(&self, _mt: &MessageThread<'_>) {
        let old = self.inner.timers.take();
        drop(old);
    }

    /// Whether timer `id` is running.
    /// ```
    /// assert!(!syrp_events::MultiTimer::new(|_mt, _id| {}).is_running(0));
    /// ```
    #[doc(alias = "isTimerRunning")]
    #[must_use]
    pub fn is_running(&self, id: i32) -> bool {
        self.interval(id).is_some()
    }

    /// The interval timer `id` was last started with, or `None` while it is stopped.
    /// ```
    /// assert_eq!(syrp_events::MultiTimer::new(|_mt, _id| {}).interval(0), None);
    /// ```
    #[doc(alias = "getTimerInterval")]
    #[must_use]
    pub fn interval(&self, id: i32) -> Option<Duration> {
        let timers = self.inner.timers.borrow();
        timers.iter().find(|(i, ..)| *i == id).map(|(_, d, _)| *d)
    }
}
