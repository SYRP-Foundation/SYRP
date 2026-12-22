// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3 (`Updater`, `LockingUpdater`) of work/specs/WP-1.2-01.md, generic over the B6 driver,
//! including the cross-thread stress tests (at least 10,000 trigger and cancel pairs).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, OnceLock, Weak};
use std::thread;

use syrp_events::{EventLoop, LockingUpdater, Updater};
use syrp_loop_api::ManualLoop;

mod common;
use common::{Driver, ms};

fn counting(lp: &impl Driver) -> (Arc<AtomicUsize>, Updater) {
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    let up = Updater::new(lp.task_sender(), move |_| _ = c.fetch_add(1, SeqCst));
    (calls, up)
}

fn coalesces<D: Driver>() {
    let lp = D::create();
    let (calls, up) = counting(&lp);
    (0..100).for_each(|_| up.trigger());
    assert!(up.is_pending());
    assert_eq!(calls.load(SeqCst), 0, "trigger ran the callback inline");
    lp.settle();
    assert_eq!(calls.load(SeqCst), 1);
    assert!(!up.is_pending());
    // From several threads at once: still one call.
    let up = Arc::new(up);
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let up = up.clone();
            thread::spawn(move || (0..1000).for_each(|_| up.trigger()))
        })
        .collect();
    workers.into_iter().for_each(|w| w.join().unwrap());
    lp.settle();
    assert_eq!(calls.load(SeqCst), 2);
}

#[test]
fn b3_many_triggers_from_any_thread_queue_one_call() {
    coalesces::<ManualLoop>();
    coalesces::<EventLoop>();
}

fn trigger_in_callback<D: Driver>() {
    let lp = D::create();
    let me: Arc<OnceLock<Weak<Updater>>> = Arc::default();
    let calls = Arc::new(AtomicUsize::new(0));
    let (m, c) = (me.clone(), calls.clone());
    let up = Arc::new(Updater::new(lp.task_sender(), move |mt| {
        let n = c.fetch_add(1, SeqCst);
        let Some(up) = m.get().and_then(Weak::upgrade) else {
            return;
        };
        if n == 0 {
            up.trigger();
            up.flush(mt); // re-entrant: does nothing, the queued task runs it
            assert!(up.is_pending());
        }
    }));
    me.set(Arc::downgrade(&up)).ok();
    up.trigger();
    lp.settle();
    assert_eq!(calls.load(SeqCst), 2);
}

#[test]
fn b3_a_trigger_inside_the_callback_schedules_one_more_run() {
    trigger_in_callback::<ManualLoop>();
    trigger_in_callback::<EventLoop>();
}

fn cancel_flush_drop<D: Driver>() {
    let lp = D::create();
    let (calls, up) = counting(&lp);
    up.trigger();
    up.cancel();
    assert!(!up.is_pending());
    lp.settle();
    assert_eq!(calls.load(SeqCst), 0);
    // flush runs a pending update now and clears it; the queued task then does nothing.
    up.trigger();
    lp.token(|mt| up.flush(mt));
    assert_eq!(calls.load(SeqCst), 1);
    lp.token(|mt| up.flush(mt));
    lp.settle();
    assert_eq!(calls.load(SeqCst), 1);
    // A trigger after a flush posts again.
    up.trigger();
    lp.settle();
    assert_eq!(calls.load(SeqCst), 2);
    // Dropping cancels.
    up.trigger();
    drop(up);
    lp.settle();
    assert_eq!(calls.load(SeqCst), 2);
}

#[test]
fn b3_cancel_flush_and_drop() {
    cancel_flush_drop::<ManualLoop>();
    cancel_flush_drop::<EventLoop>();
}

#[test]
fn b3_at_most_one_task_is_queued() {
    let lp = ManualLoop::new();
    let (_calls, up) = counting(&lp);
    for _ in 0..10 {
        up.trigger();
        up.cancel();
        up.trigger();
        lp.with_token(|mt| up.flush(mt));
    }
    assert_eq!(lp.pending_tasks(), 1);
}

/// Drives `lp` until `worker` finishes, then settles it.
fn drive_until<D: Driver>(lp: &D, worker: thread::JoinHandle<()>) {
    while !worker.is_finished() {
        if D::EXACT {
            lp.settle();
            thread::yield_now();
        } else {
            lp.pass_time(ms(1));
        }
    }
    worker.join().unwrap();
    lp.settle();
}

fn stress<D: Driver>() {
    let lp = D::create();
    let (calls, up) = counting(&lp);
    let up = Arc::new(up);
    let triggers = Arc::new(AtomicUsize::new(0));
    let (u, t) = (up.clone(), triggers.clone());
    // 4 threads x 2,500 trigger and cancel pairs, plus some triggers that are left standing.
    let worker = thread::spawn(move || {
        let threads: Vec<_> = (0..4)
            .map(|k| {
                let (u, t) = (u.clone(), t.clone());
                thread::spawn(move || {
                    for i in 0..2500 {
                        u.trigger();
                        t.fetch_add(1, SeqCst);
                        if (i + k) % 7 != 0 {
                            u.cancel();
                        }
                    }
                })
            })
            .collect();
        threads.into_iter().for_each(|h| h.join().unwrap());
    });
    drive_until(&lp, worker);
    let before = calls.load(SeqCst);
    assert!(before <= triggers.load(SeqCst));
    // The updater still works afterwards: one trigger, one call.
    up.trigger();
    lp.settle();
    assert_eq!(calls.load(SeqCst), before + 1);
}

#[test]
fn b3_stress_10000_trigger_and_cancel_pairs_across_threads() {
    stress::<ManualLoop>();
    stress::<EventLoop>();
}

fn locking_cancel_waits<D: Driver>() {
    let lp = D::create();
    let in_callback = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(AtomicUsize::new(0));
    let (inside, c) = (in_callback.clone(), calls.clone());
    let up = Arc::new(LockingUpdater::new(lp.task_sender(), move |_| {
        inside.store(true, SeqCst);
        c.fetch_add(1, SeqCst);
        for _ in 0..200 {
            std::hint::spin_loop();
        }
        inside.store(false, SeqCst);
    }));
    let (u, inside) = (up.clone(), in_callback.clone());
    let worker = thread::spawn(move || {
        for i in 0..10_000 {
            u.trigger();
            if i % 3 == 0 {
                thread::yield_now(); // give the loop a chance to start the callback
            }
            u.cancel();
            assert!(!inside.load(SeqCst), "a callback ran after cancel returned");
            assert!(!u.is_pending());
        }
    });
    drive_until(&lp, worker);
    let before = calls.load(SeqCst);
    lp.settle();
    assert_eq!(
        calls.load(SeqCst),
        before,
        "a callback started after the last cancel"
    );
}

#[test]
fn b3_locking_cancel_returns_only_when_no_callback_runs_or_will_start() {
    locking_cancel_waits::<ManualLoop>();
    locking_cancel_waits::<EventLoop>();
}

fn locking_cancel_inside_callback<D: Driver>() {
    let lp = D::create();
    let me: Arc<OnceLock<Weak<LockingUpdater>>> = Arc::default();
    let calls = Arc::new(AtomicUsize::new(0));
    let (m, c) = (me.clone(), calls.clone());
    let up = Arc::new(LockingUpdater::new(lp.task_sender(), move |mt| {
        c.fetch_add(1, SeqCst);
        let Some(up) = m.get().and_then(Weak::upgrade) else {
            return;
        };
        up.trigger();
        up.cancel(); // returns at once instead of waiting for itself
        up.flush(mt);
    }));
    me.set(Arc::downgrade(&up)).ok();
    up.trigger();
    lp.settle();
    assert_eq!(calls.load(SeqCst), 1);
    assert!(!up.is_pending());
}

#[test]
fn b3_locking_cancel_inside_the_callback_returns_at_once() {
    locking_cancel_inside_callback::<ManualLoop>();
    locking_cancel_inside_callback::<EventLoop>();
}
