// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Behaviour tests for WP-1.1-07 increment 1 (B1-B3): `HighResolutionTimer`.
//!
//! Bounds are loose on purpose: macOS coalesces ordinary waits, Windows rounds them to its
//! ~15.6 ms tick, and shared CI runners stall. The exact deadline arithmetic is tested
//! deterministically by the unit tests in `src/hires.rs`.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use syrp_thread::{HighResolutionTimer, current_thread_id};

const MS: Duration = Duration::from_millis(1);
const LONG: Duration = Duration::from_secs(10);

/// Records when each tick started.
fn recorder() -> (Arc<Mutex<Vec<Instant>>>, impl FnMut() + Send + 'static) {
    let times = Arc::new(Mutex::new(Vec::with_capacity(4096)));
    let sink = Arc::clone(&times);
    (times, move || sink.lock().unwrap().push(Instant::now()))
}

fn wait_for(mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + LONG;
    while !cond() {
        assert!(Instant::now() < deadline, "condition not met in time");
        std::thread::sleep(MS);
    }
}

#[test]
fn b1_intervals_below_one_ms_become_one_ms() {
    let timer = HighResolutionTimer::start(Duration::ZERO, || {});
    assert_eq!(timer.interval(), MS);
    timer.set_interval(Duration::from_micros(250));
    assert_eq!(timer.interval(), MS);
    timer.set_interval(7 * MS);
    assert_eq!(timer.interval(), 7 * MS);
}

#[test]
fn b1_callback_runs_on_one_dedicated_thread_and_never_overlaps() {
    let busy = Arc::new(AtomicBool::new(false));
    let overlapped = Arc::new(AtomicBool::new(false));
    let ids = Arc::new(Mutex::new(Vec::new()));
    let (b, o, i) = (Arc::clone(&busy), Arc::clone(&overlapped), Arc::clone(&ids));
    // Each callback outlasts the 1 ms interval several times over.
    let timer = HighResolutionTimer::start(MS, move || {
        if b.swap(true, Ordering::SeqCst) {
            o.store(true, Ordering::SeqCst);
        }
        i.lock().unwrap().push(current_thread_id());
        std::thread::sleep(3 * MS);
        b.store(false, Ordering::SeqCst);
    });
    wait_for(|| ids.lock().unwrap().len() >= 5);
    timer.stop();
    assert!(!overlapped.load(Ordering::SeqCst));
    let ids = ids.lock().unwrap();
    assert!(ids.iter().all(|id| *id == ids[0]));
    assert_ne!(ids[0], current_thread_id());
}

#[test]
fn b1_ticks_missed_by_an_overrun_are_skipped_not_bunched() {
    let interval = 20 * MS;
    let ends = Arc::new(Mutex::new(Vec::<(Instant, Instant)>::new()));
    let sink = Arc::clone(&ends);
    let timer = HighResolutionTimer::start(interval, move || {
        let start = Instant::now();
        let n = sink.lock().unwrap().len();
        if n == 1 {
            // Overrun three and a half deadlines.
            std::thread::sleep(70 * MS);
        }
        sink.lock().unwrap().push((start, Instant::now()));
    });
    wait_for(|| ends.lock().unwrap().len() >= 6);
    timer.stop();
    let ticks = ends.lock().unwrap();
    let overrun_end = ticks[1].1;
    // Bunching would replay the three missed ticks back to back after the overrun.
    let soon = ticks[2..]
        .iter()
        .filter(|(start, _)| *start >= overrun_end && *start < overrun_end + 10 * MS)
        .count();
    assert!(soon <= 1, "{soon} ticks ran within 10 ms of the overrun");
    // And the first tick after it waits for a deadline after the overrun's end.
    assert!(ticks[2].0 >= overrun_end);
}

#[test]
fn b2_stop_from_another_thread_waits_for_the_running_callback() {
    let entered = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(AtomicU32::new(0));
    let (e, d, c) = (Arc::clone(&entered), Arc::clone(&done), Arc::clone(&calls));
    let timer = HighResolutionTimer::start(2 * MS, move || {
        c.fetch_add(1, Ordering::SeqCst);
        e.store(true, Ordering::SeqCst);
        std::thread::sleep(100 * MS);
        d.store(true, Ordering::SeqCst);
    });
    wait_for(|| entered.load(Ordering::SeqCst));
    timer.stop();
    assert!(
        done.load(Ordering::SeqCst),
        "stop returned before the callback did"
    );
    assert!(!timer.is_running());
    let after_stop = calls.load(Ordering::SeqCst);
    std::thread::sleep(50 * MS);
    assert_eq!(calls.load(Ordering::SeqCst), after_stop);
}

#[test]
fn b2_stop_inside_the_callback_does_not_deadlock() {
    let cell: Arc<OnceLock<HighResolutionTimer>> = Arc::new(OnceLock::new());
    let calls = Arc::new(AtomicU32::new(0));
    let (tx, rx) = mpsc::channel();
    let (inner, c) = (Arc::clone(&cell), Arc::clone(&calls));
    let timer = HighResolutionTimer::start(2 * MS, move || {
        // Ticks before the test stores the timer are not counted.
        let Some(t) = inner.get() else { return };
        if c.fetch_add(1, Ordering::SeqCst) + 1 == 3 {
            t.stop();
            // Takes effect after return; the state already says stopped.
            let _ = tx.send(t.is_running());
        }
    });
    assert!(cell.set(timer).is_ok());
    assert!(!rx.recv_timeout(LONG).unwrap());
    std::thread::sleep(30 * MS);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(!cell.get().unwrap().is_running());
}

#[test]
fn b2_set_interval_inside_the_callback_applies_after_it_returns() {
    let cell: Arc<OnceLock<HighResolutionTimer>> = Arc::new(OnceLock::new());
    let times = Arc::new(Mutex::new(Vec::new()));
    let (inner, sink) = (Arc::clone(&cell), Arc::clone(&times));
    let timer = HighResolutionTimer::start(2 * MS, move || {
        let Some(timer) = inner.get() else { return };
        let mut t = sink.lock().unwrap();
        t.push(Instant::now());
        if t.len() == 2 {
            timer.set_interval(40 * MS);
        }
    });
    let _ = cell.set(timer);
    wait_for(|| times.lock().unwrap().len() >= 4);
    let timer = cell.get().unwrap();
    timer.stop();
    assert_eq!(timer.interval(), 40 * MS);
    let t = times.lock().unwrap();
    // Re-anchored when the callback returned, so the next gap is a whole new interval.
    for pair in t[1..4].windows(2) {
        assert!(pair[1] - pair[0] >= 30 * MS, "gap {:?}", pair[1] - pair[0]);
    }
}

#[test]
fn b2_set_interval_restarts_a_stopped_timer() {
    let (times, record) = recorder();
    let timer = HighResolutionTimer::start(2 * MS, record);
    wait_for(|| !times.lock().unwrap().is_empty());
    timer.stop();
    let stopped_at = Instant::now();
    timer.set_interval(3 * MS);
    assert!(timer.is_running());
    wait_for(|| times.lock().unwrap().iter().any(|t| *t > stopped_at));
}

#[test]
fn b2_dropping_the_timer_stops_it_and_releases_the_callback() {
    let token = Arc::new(());
    let held = Arc::clone(&token);
    let calls = Arc::new(AtomicU32::new(0));
    let c = Arc::clone(&calls);
    let timer = HighResolutionTimer::start(MS, move || {
        let _ = &held;
        c.fetch_add(1, Ordering::SeqCst);
    });
    wait_for(|| calls.load(Ordering::SeqCst) >= 2);
    drop(timer);
    // The thread was joined, so the closure (and its clone of `token`) is gone.
    assert_eq!(Arc::strong_count(&token), 1);
    let n = calls.load(Ordering::SeqCst);
    std::thread::sleep(20 * MS);
    assert_eq!(calls.load(Ordering::SeqCst), n);
}

#[test]
fn b2_dropping_the_timer_inside_its_callback_does_not_deadlock() {
    let slot: Arc<Mutex<Option<HighResolutionTimer>>> = Arc::new(Mutex::new(None));
    let calls = Arc::new(AtomicU32::new(0));
    let (tx, rx) = mpsc::channel();
    let (inner, c) = (Arc::clone(&slot), Arc::clone(&calls));
    let timer = HighResolutionTimer::start(2 * MS, move || {
        c.fetch_add(1, Ordering::SeqCst);
        let taken = inner.lock().unwrap().take();
        if let Some(t) = taken {
            drop(t);
            let _ = tx.send(());
        }
    });
    *slot.lock().unwrap() = Some(timer);
    rx.recv_timeout(LONG).unwrap();
    std::thread::sleep(30 * MS);
    let n = calls.load(Ordering::SeqCst);
    std::thread::sleep(30 * MS);
    assert_eq!(calls.load(Ordering::SeqCst), n);
}

#[test]
fn b2_a_panicking_callback_stops_the_timer() {
    let timer = HighResolutionTimer::start(MS, || panic!("callback failure (expected)"));
    wait_for(|| !timer.is_running());
    timer.stop();
    timer.set_interval(2 * MS);
    assert!(!timer.is_running());
}

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

#[test]
fn b3_five_ms_timer_fires_50_to_101_times_in_500_ms() {
    let interval = 5 * MS;
    let window = 500 * MS;
    let (times, record) = recorder();
    let t0 = Instant::now();
    let timer = HighResolutionTimer::start(interval, record);
    while t0.elapsed() < window + 20 * MS {
        std::thread::sleep(MS);
    }
    timer.stop();
    let times: Vec<Instant> = times
        .lock()
        .unwrap()
        .iter()
        .copied()
        .filter(|t| *t <= t0 + window)
        .collect();
    let n = times.len();
    assert!((50..=101).contains(&n), "{n} ticks in 500 ms");
    let gaps: Vec<Duration> = times.windows(2).map(|p| p[1] - p[0]).collect();
    let m = median(gaps);
    assert!(
        m >= interval * 6 / 10 && m <= interval * 14 / 10,
        "median gap {m:?}"
    );
}

/// Jitter benchmark: median and 99th-percentile lateness of a 10 ms timer over 5 s (lateness
/// is measured from the grid `t0 + k × interval`, so it is read modulo the interval). Run with
/// `cargo test -p syrp-thread --release --test hires -- --ignored --nocapture` and record the
/// result in the crate `AGENTS.md`. CI does not run it.
#[test]
#[ignore = "benchmark; records numbers rather than checking them"]
fn b3_jitter_benchmark() {
    let interval = 10 * MS;
    let (times, record) = recorder();
    let t0 = Instant::now();
    let timer = HighResolutionTimer::start(interval, record);
    std::thread::sleep(Duration::from_secs(5));
    timer.stop();
    let step = interval.as_nanos();
    let mut late: Vec<Duration> = times
        .lock()
        .unwrap()
        .iter()
        .map(|t| {
            let since = (*t - t0).as_nanos();
            Duration::from_nanos(u64::try_from(since % step).unwrap())
        })
        .collect();
    late.sort();
    let p = |q: usize| late[(late.len() * q / 100).min(late.len() - 1)];
    // The minimum is mostly thread start-up (the grid starts slightly before the timer's own
    // anchor), so it is printed too.
    println!(
        "{} ticks on {}: lateness min {:?}, median {:?}, p99 {:?}",
        late.len(),
        std::env::consts::OS,
        late[0],
        p(50),
        p(99)
    );
}
