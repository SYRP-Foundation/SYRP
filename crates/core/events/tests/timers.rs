// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1 (`Timer`, `TimedCallback`, `call_after_delay`) and B2 (`MultiTimer`) of
//! work/specs/WP-1.2-01.md, generic over the B6 driver: exact counts on `ManualLoop`, loose
//! bounds on `EventLoop` (macOS coalesces waits, Windows waits are tick-granular).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use syrp_events::{EventLoop, MultiTimer, TimedCallback, Timer, call_after_delay};
use syrp_loop_api::{ManualLoop, TimerGuard};

mod common;
use common::{Driver, assert_count, ms};

fn counter() -> (
    Rc<Cell<usize>>,
    impl FnMut(&syrp_loop_api::MessageThread<'_>) + 'static,
) {
    let count = Rc::new(Cell::new(0));
    let c = count.clone();
    (count, move |_: &_| c.set(c.get() + 1))
}

fn timer_fires_every_interval<D: Driver>() {
    let lp = D::create();
    let (count, f) = counter();
    let t = Timer::new(f);
    let start = lp.clock();
    lp.token(|mt| t.start(&lp, mt, ms(10)));
    assert!(t.is_running());
    assert_eq!(t.interval(), Some(ms(10)));
    lp.pass_time(ms(100));
    assert_count::<D>(count.get(), ms(10), lp.clock() - start);
}

#[test]
fn b1_timer_fires_every_interval_while_running() {
    timer_fires_every_interval::<ManualLoop>();
    timer_fires_every_interval::<EventLoop>();
}

fn restart_resets_phase<D: Driver>() {
    let lp = Rc::new(D::create());
    let first: Rc<Cell<Option<Duration>>> = Rc::default();
    let (fst, weak) = (first.clone(), Rc::downgrade(&lp));
    // Records the loop time of the first firing, read inside the callback.
    let t = Timer::new(move |_| {
        if fst.get().is_none() {
            fst.set(weak.upgrade().map(|lp| lp.clock()));
        }
    });
    lp.token(|mt| t.start(&*lp, mt, ms(200)));
    lp.pass_time(ms(120));
    first.set(None); // only firings after the restart count
    let restarted = lp.clock();
    lp.token(|mt| t.start(&*lp, mt, ms(200)));
    lp.pass_time(ms(400));
    let fired = first.get().expect("the restarted timer fired");
    // The old phase would have fired 80 ms after the restart.
    assert!(
        fired >= restarted + ms(200),
        "fired at {fired:?}, restarted at {restarted:?}"
    );
}

#[test]
fn b1_restarting_a_running_timer_resets_its_phase() {
    restart_resets_phase::<ManualLoop>();
    restart_resets_phase::<EventLoop>();
}

fn zero_interval_stops<D: Driver>() {
    let lp = D::create();
    let (count, f) = counter();
    let t = Timer::new(f);
    lp.token(|mt| {
        t.start(&lp, mt, ms(5));
        t.start(&lp, mt, Duration::ZERO);
    });
    assert!(!t.is_running());
    assert_eq!(t.interval(), None);
    lp.token(|mt| {
        t.start_hz(&lp, mt, 50);
        assert_eq!(t.interval(), Some(ms(20)));
        t.start_hz(&lp, mt, 0);
    });
    assert!(!t.is_running());
    lp.pass_time(ms(40));
    assert_eq!(count.get(), 0);
}

#[test]
fn b1_a_zero_interval_or_zero_hz_stops_the_timer() {
    zero_interval_stops::<ManualLoop>();
    zero_interval_stops::<EventLoop>();
}

fn stop_inside_callback<D: Driver>() {
    let lp = D::create();
    let count = Rc::new(Cell::new(0));
    let c = count.clone();
    let t = Rc::new_cyclic(|me: &Weak<Timer>| {
        let me = me.clone();
        Timer::new(move |mt| {
            c.set(c.get() + 1);
            me.upgrade().unwrap().stop(mt);
        })
    });
    lp.token(|mt| t.start(&lp, mt, ms(5)));
    lp.pass_time(ms(60));
    assert_eq!(count.get(), 1);
    assert!(!t.is_running());
}

#[test]
fn b1_stopping_inside_the_callback_means_no_further_call() {
    stop_inside_callback::<ManualLoop>();
    stop_inside_callback::<EventLoop>();
}

fn restart_inside_callback<D: Driver>() {
    let lp = Rc::new(D::create());
    let count = Rc::new(Cell::new(0));
    let (c, weak_lp) = (count.clone(), Rc::downgrade(&lp));
    let t = Rc::new_cyclic(|me: &Weak<Timer>| {
        let me = me.clone();
        Timer::new(move |mt| {
            c.set(c.get() + 1);
            let (Some(t), Some(lp)) = (me.upgrade(), weak_lp.upgrade()) else {
                return;
            };
            t.start(&*lp, mt, ms(1000));
        })
    });
    lp.token(|mt| t.start(&*lp, mt, ms(5)));
    lp.pass_time(ms(100));
    assert_eq!(count.get(), 1);
    assert_eq!(t.interval(), Some(ms(1000)));
}

#[test]
fn b1_restarting_inside_the_callback_replaces_the_old_schedule() {
    restart_inside_callback::<ManualLoop>();
    restart_inside_callback::<EventLoop>();
}

fn dropping_stops<D: Driver>() {
    let lp = D::create();
    let (count, f) = counter();
    let t = Timer::new(f);
    lp.token(|mt| t.start(&lp, mt, ms(5)));
    drop(t);
    lp.pass_time(ms(30));
    assert_eq!(count.get(), 0);
    // Dropped inside its own callback.
    let slot: Rc<RefCell<Option<Timer>>> = Rc::default();
    let (s, c) = (slot.clone(), count.clone());
    let t = Timer::new(move |_| {
        c.set(c.get() + 1);
        drop(s.borrow_mut().take());
    });
    lp.token(|mt| t.start(&lp, mt, ms(5)));
    *slot.borrow_mut() = Some(t);
    lp.pass_time(ms(60));
    assert_eq!(count.get(), 1);
}

#[test]
fn b1_dropping_the_timer_stops_it_even_inside_its_callback() {
    dropping_stops::<ManualLoop>();
    dropping_stops::<EventLoop>();
}

fn call_after_delay_once<D: Driver>() {
    let lp = D::create();
    let count = Rc::new(Cell::new(0));
    let c = count.clone();
    let _g = lp.token(|mt| call_after_delay(&lp, mt, ms(10), move |_| c.set(c.get() + 1)));
    lp.pass_time(ms(80));
    assert_eq!(count.get(), 1);
    // Dropping the guard first cancels it.
    let c = count.clone();
    drop(lp.token(|mt| call_after_delay(&lp, mt, ms(10), move |_| c.set(c.get() + 1))));
    lp.pass_time(ms(40));
    assert_eq!(count.get(), 1);
    // The callback may drop the guard itself.
    let slot: Rc<RefCell<Option<TimerGuard>>> = Rc::default();
    let (s, c) = (slot.clone(), count.clone());
    let g = lp.token(|mt| {
        call_after_delay(&lp, mt, ms(5), move |_| {
            c.set(c.get() + 1);
            drop(s.borrow_mut().take());
        })
    });
    *slot.borrow_mut() = Some(g);
    lp.pass_time(ms(40));
    assert_eq!(count.get(), 2);
}

#[test]
fn b1_call_after_delay_fires_once_and_its_guard_cancels() {
    call_after_delay_once::<ManualLoop>();
    call_after_delay_once::<EventLoop>();
}

#[test]
fn b1_timed_callback_is_a_timer_over_a_closure() {
    let lp = ManualLoop::new();
    let (count, f) = counter();
    let t: TimedCallback = Timer::new(f);
    lp.with_token(|mt| t.start(&lp, mt, ms(4)));
    lp.advance(ms(20));
    assert_eq!(count.get(), 5);
}

fn multi_ids_are_independent<D: Driver>() {
    let lp = D::create();
    let seen: Rc<RefCell<Vec<i32>>> = Rc::default();
    let s = seen.clone();
    let t = MultiTimer::new(move |_, id| s.borrow_mut().push(id));
    let start = lp.clock();
    lp.token(|mt| {
        t.start(&lp, mt, 1, ms(10));
        t.start(&lp, mt, 2, ms(25));
    });
    assert_eq!(
        (t.interval(1), t.interval(2), t.interval(3)),
        (Some(ms(10)), Some(ms(25)), None)
    );
    lp.pass_time(ms(100));
    let elapsed = lp.clock() - start;
    let count = |id| seen.borrow().iter().filter(|&&i| i == id).count();
    assert_count::<D>(count(1), ms(10), elapsed);
    assert_count::<D>(count(2), ms(25), elapsed);
    lp.token(|mt| t.stop(mt, 1));
    assert!(!t.is_running(1) && t.is_running(2));
    seen.borrow_mut().clear();
    lp.pass_time(ms(60));
    assert_eq!(count(1), 0);
    assert!(count(2) >= 1);
    lp.token(|mt| t.stop_all(mt));
    assert!(!t.is_running(2));
}

#[test]
fn b2_multi_timer_ids_are_independent_and_the_callback_gets_the_id() {
    multi_ids_are_independent::<ManualLoop>();
    multi_ids_are_independent::<EventLoop>();
}

fn multi_order<D: Driver>() {
    let lp = D::create();
    let seen: Rc<RefCell<Vec<i32>>> = Rc::default();
    let s = seen.clone();
    let t = MultiTimer::new(move |_, id| s.borrow_mut().push(id));
    lp.token(|mt| {
        t.start(&lp, mt, 5, ms(20));
        t.start(&lp, mt, 3, ms(20));
    });
    lp.pass_time(ms(30));
    assert_eq!(seen.borrow()[..2], [5, 3]);
    // Restarting id 5 puts it after id 3, with a new phase.
    lp.token(|mt| {
        t.stop_all(mt);
        t.start(&lp, mt, 5, ms(20));
        t.start(&lp, mt, 3, ms(20));
        t.start(&lp, mt, 5, ms(20));
    });
    seen.borrow_mut().clear();
    lp.pass_time(ms(30));
    assert_eq!(seen.borrow()[..2], [3, 5]);
}

#[test]
fn b2_ids_due_together_fire_in_start_order_and_a_restart_moves_to_the_back() {
    multi_order::<ManualLoop>();
    multi_order::<EventLoop>();
}

fn multi_stop_and_drop_inside_callback<D: Driver>() {
    let lp = D::create();
    let seen: Rc<RefCell<Vec<i32>>> = Rc::default();
    let s = seen.clone();
    let t = Rc::new_cyclic(|me: &Weak<MultiTimer>| {
        let me = me.clone();
        MultiTimer::new(move |mt, id| {
            s.borrow_mut().push(id);
            if id == 1 {
                me.upgrade().unwrap().stop(mt, 1);
            }
        })
    });
    lp.token(|mt| {
        t.start(&lp, mt, 1, ms(5));
        t.start(&lp, mt, 2, ms(5));
    });
    lp.pass_time(ms(60));
    assert_eq!(seen.borrow().iter().filter(|&&i| i == 1).count(), 1);
    assert!(seen.borrow().iter().filter(|&&i| i == 2).count() >= 1);
    // Dropping the whole MultiTimer inside its callback stops every id.
    let slot: Rc<RefCell<Option<Rc<MultiTimer>>>> = Rc::new(RefCell::new(Some(t)));
    let count = Rc::new(Cell::new(0));
    let (sl, c) = (slot.clone(), count.clone());
    let t2 = Rc::new(MultiTimer::new(move |_, _| {
        c.set(c.get() + 1);
        drop(sl.borrow_mut().take());
    }));
    lp.token(|mt| t2.start(&lp, mt, 9, ms(5)));
    *slot.borrow_mut() = Some(t2);
    seen.borrow_mut().clear();
    lp.pass_time(ms(60));
    assert_eq!(count.get(), 1);
}

#[test]
fn b2_stopping_an_id_or_dropping_the_multi_timer_inside_the_callback() {
    multi_stop_and_drop_inside_callback::<ManualLoop>();
    multi_stop_and_drop_inside_callback::<EventLoop>();
}
