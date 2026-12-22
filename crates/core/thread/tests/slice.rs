// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Behaviour tests for WP-1.1-07 increment 2 (B4-B6): `TimeSliceClient` and `TimeSliceThread`.
//!
//! Ordering is tested with a frozen, hand-stepped clock (`TimeSliceThread::with_clock`), so
//! no assertion depends on how long the OS takes to wake a thread.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use syrp_thread::{
    ClientId, Diagnostic, Priority, Slice, TimeSliceClient, TimeSliceThread, current_thread_id,
};

const MS: Duration = Duration::from_millis(1);
const LONG: Duration = Duration::from_secs(10);

fn wait_for(mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + LONG;
    while !cond() {
        assert!(Instant::now() < deadline, "condition not met in time");
        std::thread::sleep(MS);
    }
}

/// A clock that only moves when the test says so.
#[derive(Clone)]
struct FakeClock {
    base: Instant,
    offset_ns: Arc<AtomicU64>,
}

impl FakeClock {
    fn new() -> Self {
        Self {
            base: Instant::now(),
            offset_ns: Arc::new(AtomicU64::new(0)),
        }
    }
    fn now(&self) -> Instant {
        self.base + Duration::from_nanos(self.offset_ns.load(Ordering::SeqCst))
    }
    fn advance(&self, by: Duration) {
        let ns = u64::try_from(by.as_nanos()).unwrap();
        self.offset_ns.fetch_add(ns, Ordering::SeqCst);
    }
}

type Log = Arc<Mutex<Vec<&'static str>>>;

/// Logs its name on every slice and then asks for `next`.
struct Named {
    name: &'static str,
    log: Log,
    next: Slice,
}

impl TimeSliceClient for Named {
    fn use_time_slice(&mut self) -> Slice {
        self.log.lock().unwrap().push(self.name);
        self.next
    }
}

fn named(name: &'static str, log: &Log, next: Slice) -> Box<Named> {
    Box::new(Named {
        name,
        log: Arc::clone(log),
        next,
    })
}

fn log_len(log: &Log) -> usize {
    log.lock().unwrap().len()
}

/// Counts drops, to prove `Done` and panicking clients are dropped.
struct DropFlag(Arc<AtomicBool>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[test]
fn b4_slice_variants_drive_rescheduling() {
    let thread = TimeSliceThread::new("b4");
    let again = Arc::new(AtomicU32::new(0));
    let later = Arc::new(AtomicU32::new(0));
    let dropped = Arc::new(AtomicBool::new(false));
    let (a, l) = (Arc::clone(&again), Arc::clone(&later));
    let flag = DropFlag(Arc::clone(&dropped));
    thread.add_client(
        Box::new(move || {
            a.fetch_add(1, Ordering::SeqCst);
            Slice::Again
        }),
        Duration::ZERO,
    );
    thread.add_client(
        Box::new(move || {
            l.fetch_add(1, Ordering::SeqCst);
            Slice::After(Duration::from_secs(60))
        }),
        Duration::ZERO,
    );
    let done = thread.add_client(
        Box::new(move || {
            let _ = &flag;
            Slice::Done
        }),
        Duration::ZERO,
    );
    thread.start(Priority::Normal).unwrap();
    wait_for(|| again.load(Ordering::SeqCst) > 20 && dropped.load(Ordering::SeqCst));
    // `Again` keeps running; `After(60 s)` ran once and now waits; `Done` left and was dropped.
    assert_eq!(later.load(Ordering::SeqCst), 1);
    assert!(!thread.client_ids().contains(&done));
    assert_eq!(thread.num_clients(), 2);
    thread.stop(LONG).unwrap();
}

#[test]
fn b5_earliest_due_runs_first_with_ties_in_add_order() {
    let clock = FakeClock::new();
    let c = clock.clone();
    let thread = TimeSliceThread::with_clock("b5-order", move || c.now());
    let log: Log = Arc::default();
    let after = Slice::After(10 * MS);
    thread.add_client(named("a", &log, after), Duration::ZERO);
    thread.add_client(named("b", &log, after), Duration::ZERO);
    thread.add_client(named("late", &log, Slice::Done), 5 * MS);
    thread.add_client(named("early", &log, Slice::Done), 2 * MS);
    thread.add_client(named("c", &log, after), Duration::ZERO);
    thread.start(Priority::Normal).unwrap();
    // Time is frozen at 0: only the three clients due now run, in add order.
    wait_for(|| log_len(&log) == 3);
    clock.advance(5 * MS);
    // At 5 ms, "early" (due 2 ms) runs before "late" (due 5 ms).
    wait_for(|| log_len(&log) == 5);
    clock.advance(5 * MS);
    // At 10 ms, a, b and c are due together again: add order breaks the tie.
    wait_for(|| log_len(&log) == 8);
    thread.stop(LONG).unwrap();
    assert_eq!(
        *log.lock().unwrap(),
        ["a", "b", "c", "early", "late", "a", "b", "c"]
    );
}

#[test]
fn b5_move_to_front_runs_a_waiting_client_next() {
    let clock = FakeClock::new();
    let c = clock.clone();
    let thread = TimeSliceThread::with_clock("b5-front", move || c.now());
    let log: Log = Arc::default();
    thread.add_client(named("a", &log, Slice::Done), 10 * MS);
    thread.add_client(named("b", &log, Slice::Done), 10 * MS);
    let last = thread.add_client(named("c", &log, Slice::Done), 10 * MS);
    thread.start(Priority::Normal).unwrap();
    assert!(thread.move_to_front(last));
    wait_for(|| log_len(&log) == 1);
    clock.advance(10 * MS);
    wait_for(|| log_len(&log) == 3);
    assert_eq!(*log.lock().unwrap(), ["c", "a", "b"]);
    assert!(!thread.move_to_front(last), "c returned Done and is gone");
    thread.stop(LONG).unwrap();
}

#[test]
fn b5_client_ids_and_count_follow_add_and_remove() {
    let thread = TimeSliceThread::new("b5-ids");
    let log: Log = Arc::default();
    let ids: Vec<ClientId> = (0..3)
        .map(|_| thread.add_client(named("x", &log, Slice::Done), Duration::ZERO))
        .collect();
    assert_eq!(thread.client_ids(), ids);
    assert_eq!(thread.num_clients(), 3);
    assert!(thread.remove_client(ids[1]).is_some());
    assert_eq!(thread.client_ids(), [ids[0], ids[2]]);
    assert!(thread.remove_client(ids[1]).is_none());
    let fresh = thread.add_client(named("y", &log, Slice::Done), Duration::ZERO);
    assert!(!ids.contains(&fresh), "ids are not reused");
    assert_eq!(log_len(&log), 0, "nothing runs before start");
}

#[test]
fn b5_thread_sleeps_while_nothing_is_due_and_wakes_on_add() {
    let thread = TimeSliceThread::new("b5-wake");
    thread.start(Priority::Normal).unwrap();
    let calls = Arc::new(AtomicU32::new(0));
    let c = Arc::clone(&calls);
    std::thread::sleep(20 * MS);
    // Nothing was due, so the thread sleeps with no timeout; only the add can wake it.
    thread.add_client(
        Box::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
            Slice::After(Duration::from_secs(60))
        }),
        Duration::ZERO,
    );
    wait_for(|| calls.load(Ordering::SeqCst) == 1);
    std::thread::sleep(50 * MS);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "not due again for a minute"
    );
    thread.stop(LONG).unwrap();
}

#[test]
fn b5_remove_client_waits_for_a_running_slice_and_stops_calls() {
    let thread = TimeSliceThread::new("b5-remove");
    let busy = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(AtomicU32::new(0));
    let (b, c) = (Arc::clone(&busy), Arc::clone(&calls));
    let id = thread.add_client(
        Box::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
            b.store(true, Ordering::SeqCst);
            std::thread::sleep(100 * MS);
            b.store(false, Ordering::SeqCst);
            Slice::Again
        }),
        Duration::ZERO,
    );
    thread.start(Priority::Normal).unwrap();
    wait_for(|| busy.load(Ordering::SeqCst));
    let back = thread.remove_client(id);
    assert!(
        back.is_some(),
        "a client that wants more time is handed back"
    );
    assert!(
        !busy.load(Ordering::SeqCst),
        "returned while the client was running"
    );
    let n = calls.load(Ordering::SeqCst);
    std::thread::sleep(50 * MS);
    assert_eq!(calls.load(Ordering::SeqCst), n);
    assert_eq!(thread.num_clients(), 0);
    thread.stop(LONG).unwrap();
}

#[test]
fn b5_client_can_remove_itself_and_use_the_thread() {
    let thread = Arc::new(OnceLock::<TimeSliceThread>::new());
    let my_id = Arc::new(OnceLock::<ClientId>::new());
    let (tx, rx) = mpsc::channel();
    let dropped = Arc::new(AtomicBool::new(false));
    let (t, id, flag) = (
        Arc::clone(&thread),
        Arc::clone(&my_id),
        DropFlag(Arc::clone(&dropped)),
    );
    let _ = thread.set(TimeSliceThread::new("b5-self"));
    let ts = thread.get().unwrap();
    let added = ts.add_client(
        Box::new(move || {
            let _ = &flag;
            let (Some(ts), Some(id)) = (t.get(), id.get()) else {
                return Slice::Again;
            };
            let _ = tx.send((ts.num_clients(), ts.remove_client(*id).is_none()));
            Slice::Again
        }),
        Duration::ZERO,
    );
    let _ = my_id.set(added);
    ts.start(Priority::Normal).unwrap();
    assert_eq!(rx.recv_timeout(LONG).unwrap(), (1, true));
    wait_for(|| dropped.load(Ordering::SeqCst));
    assert_eq!(ts.num_clients(), 0);
    ts.stop(LONG).unwrap();
}

#[test]
fn b5_done_and_panicking_clients_are_dropped() {
    let thread = TimeSliceThread::new("b5-drop");
    let done = Arc::new(AtomicBool::new(false));
    let panicked = Arc::new(AtomicBool::new(false));
    let (f1, f2) = (DropFlag(Arc::clone(&done)), DropFlag(Arc::clone(&panicked)));
    thread.add_client(
        Box::new(move || {
            let _ = &f1;
            Slice::Done
        }),
        Duration::ZERO,
    );
    thread.add_client(
        Box::new(move || {
            let _ = &f2;
            panic!("client failure (expected)")
        }),
        Duration::ZERO,
    );
    thread.start(Priority::Normal).unwrap();
    wait_for(|| done.load(Ordering::SeqCst) && panicked.load(Ordering::SeqCst));
    assert_eq!(thread.num_clients(), 0);
    assert!(
        thread.is_running(),
        "a panicking client does not end the thread"
    );
    thread.stop(LONG).unwrap();
}

#[test]
fn b5_stop_keeps_clients_and_start_resumes_them() {
    let thread = TimeSliceThread::new("b5-restart");
    let calls = Arc::new(AtomicU32::new(0));
    let c = Arc::clone(&calls);
    thread.add_client(
        Box::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
            Slice::After(2 * MS)
        }),
        Duration::ZERO,
    );
    thread.start(Priority::Normal).unwrap();
    thread.start(Priority::Normal).unwrap(); // already running: no second worker
    wait_for(|| calls.load(Ordering::SeqCst) >= 1);
    thread.stop(LONG).unwrap();
    assert!(!thread.is_running());
    assert_eq!(thread.num_clients(), 1);
    let n = calls.load(Ordering::SeqCst);
    std::thread::sleep(20 * MS);
    assert_eq!(calls.load(Ordering::SeqCst), n);
    thread.start(Priority::Low).unwrap();
    wait_for(|| calls.load(Ordering::SeqCst) > n);
    thread.stop(LONG).unwrap();
}

#[test]
fn b5_stop_from_inside_a_client_returns_at_once() {
    let thread = Arc::new(OnceLock::<TimeSliceThread>::new());
    let (tx, rx) = mpsc::channel();
    let t = Arc::clone(&thread);
    let _ = thread.set(TimeSliceThread::new("b5-stop-in"));
    let ts = thread.get().unwrap();
    ts.add_client(
        Box::new(move || {
            if let Some(ts) = t.get() {
                let _ = tx.send((ts.stop(Duration::ZERO), current_thread_id()));
            }
            Slice::Again
        }),
        Duration::ZERO,
    );
    ts.start(Priority::Normal).unwrap();
    let (result, worker) = rx.recv_timeout(LONG).unwrap();
    assert_eq!(result, Ok(()));
    assert_ne!(worker, current_thread_id());
    assert!(!ts.is_running());
    assert_eq!(ts.num_clients(), 1);
}

#[test]
fn b6_stop_timeout_reports_syrp_thread_0001() {
    let thread = TimeSliceThread::new("b6");
    let (entered_tx, entered) = mpsc::channel();
    let (release, gate) = mpsc::channel::<()>();
    let calls = Arc::new(AtomicU32::new(0));
    let c = Arc::clone(&calls);
    thread.add_client(
        Box::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
            let _ = entered_tx.send(());
            let _ = gate.recv();
            Slice::Again
        }),
        Duration::ZERO,
    );
    thread.start(Priority::Normal).unwrap();
    entered.recv_timeout(LONG).unwrap();
    let err = thread.stop(10 * MS).unwrap_err();
    assert_eq!(err.code().as_str(), "SYRP-THREAD-0001");
    // A new worker may start at once; the old one calls nothing after its slice returns.
    thread.start(Priority::Normal).unwrap();
    release.send(()).unwrap();
    entered.recv_timeout(LONG).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    drop(release);
    thread.stop(LONG).unwrap();
}
