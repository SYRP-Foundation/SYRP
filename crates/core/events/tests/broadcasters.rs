// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B4 (`Broadcaster<T>`) and B5 (`ActionBroadcaster`) of work/specs/WP-1.2-01.md, generic over
//! the B6 driver: coalescing, ordering, drop inside a callback and cross-thread sends.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::thread;

use syrp_events::{
    ActionBroadcaster, Broadcaster, ChangeBroadcaster, EventLoop, Subscription, Timer, Updater,
};
use syrp_loop_api::{ManualLoop, MessageThread, TaskSender};

mod common;
use common::{Driver, ms};

type Log<T> = Rc<RefCell<Vec<T>>>;

fn is_send_sync<T: Send + Sync>() {}

/// A listener that logs `(name, value)`.
fn logger<T: Clone + 'static>(
    log: &Log<(char, T)>,
    name: char,
) -> impl FnMut(&MessageThread<'_>, &T) + 'static {
    let log = log.clone();
    move |_, v| log.borrow_mut().push((name, v.clone()))
}

fn coalesces_with_the_last_value<D: Driver>() {
    let lp = D::create();
    let b = Broadcaster::new(lp.task_sender());
    let log: Log<(char, i32)> = Rc::default();
    let _s = lp.token(|mt| b.subscribe(mt, logger(&log, 'a')));
    (1..=3).for_each(|v| b.send(v));
    assert!(log.borrow().is_empty(), "send delivered inline");
    lp.settle();
    assert_eq!(*log.borrow(), [('a', 3)]);
    b.send(4);
    lp.settle();
    assert_eq!(log.borrow().len(), 2);
}

#[test]
fn b4_sends_before_delivery_coalesce_into_one_with_the_last_value() {
    is_send_sync::<Broadcaster<String>>();
    is_send_sync::<ActionBroadcaster>();
    coalesces_with_the_last_value::<ManualLoop>();
    coalesces_with_the_last_value::<EventLoop>();
}

fn send_now_and_dispatch_pending<D: Driver>() {
    let lp = D::create();
    let b: ChangeBroadcaster = Broadcaster::new(lp.task_sender());
    let log: Log<(char, ())> = Rc::default();
    let _s = lp.token(|mt| b.subscribe(mt, logger(&log, 'a')));
    lp.token(|mt| b.send_now(mt, ()));
    assert_eq!(log.borrow().len(), 1);
    b.send(());
    lp.token(|mt| b.dispatch_pending(mt));
    assert_eq!(log.borrow().len(), 2);
    lp.token(|mt| b.dispatch_pending(mt)); // nothing pending
    lp.settle(); // the queued task finds nothing
    assert_eq!(log.borrow().len(), 2);
    // Dropping the broadcaster cancels a pending delivery.
    b.send(());
    drop(b);
    lp.settle();
    assert_eq!(log.borrow().len(), 2);
}

#[test]
fn b4_send_now_is_synchronous_and_dispatch_pending_flushes() {
    send_now_and_dispatch_pending::<ManualLoop>();
    send_now_and_dispatch_pending::<EventLoop>();
}

/// Lets one subscription-rules suite drive both broadcasters.
trait Source: 'static {
    fn make(sender: TaskSender) -> Self;
    fn sub(&self, mt: &MessageThread<'_>, f: Box<dyn FnMut(&MessageThread<'_>)>) -> Subscription;
    /// Sends one asynchronous message or value.
    fn fire(&self);
}

impl Source for Broadcaster<i32> {
    fn make(sender: TaskSender) -> Self {
        Broadcaster::new(sender)
    }
    fn sub(
        &self,
        mt: &MessageThread<'_>,
        mut f: Box<dyn FnMut(&MessageThread<'_>)>,
    ) -> Subscription {
        self.subscribe(mt, move |mt, _| f(mt))
    }
    fn fire(&self) {
        self.send(0);
    }
}

impl Source for ActionBroadcaster {
    fn make(sender: TaskSender) -> Self {
        ActionBroadcaster::new(sender)
    }
    fn sub(
        &self,
        mt: &MessageThread<'_>,
        mut f: Box<dyn FnMut(&MessageThread<'_>)>,
    ) -> Subscription {
        self.subscribe(mt, move |mt, _| f(mt))
    }
    fn fire(&self) {
        self.send_action_message("x");
    }
}

type Subs = Rc<RefCell<Vec<Option<Subscription>>>>;

fn subscription_rules<D: Driver, S: Source>() {
    let lp = D::create();
    let src = Rc::new(S::make(lp.task_sender()));
    let log: Log<char> = Rc::default();
    let subs: Subs = Rc::default();
    let logging = |name: char, mut then: Box<dyn FnMut(&MessageThread<'_>)>| {
        let l = log.clone();
        Box::new(move |mt: &MessageThread<'_>| {
            l.borrow_mut().push(name);
            then(mt);
        }) as Box<dyn FnMut(&MessageThread<'_>)>
    };
    // a: on its first call subscribes d and drops c, which has not run yet.
    let (s, src2, d) = (subs.clone(), src.clone(), logging('d', Box::new(|_| {})));
    let mut d = Some(d);
    let a = logging(
        'a',
        Box::new(move |mt| {
            if let Some(d) = d.take() {
                let d = src2.sub(mt, d);
                s.borrow_mut().push(Some(d));
                let c = s.borrow_mut()[2].take();
                drop(c);
            }
        }),
    );
    // b: drops its own subscription.
    let s = subs.clone();
    let b = logging(
        'b',
        Box::new(move |_| {
            let me = s.borrow_mut()[1].take();
            drop(me);
        }),
    );
    let c = logging('c', Box::new(|_| {}));
    let made = lp.token(|mt| [a, b, c].map(|f| Some(src.sub(mt, f))));
    subs.borrow_mut().extend(made);
    src.fire();
    lp.settle();
    assert_eq!(
        *log.borrow(),
        ['a', 'b'],
        "c removed, d added during the delivery"
    );
    log.borrow_mut().clear();
    src.fire();
    lp.settle();
    assert_eq!(
        *log.borrow(),
        ['a', 'd'],
        "subscription order, with b and c gone"
    );
    let all: Vec<_> = subs.borrow_mut().drain(..).collect();
    drop(all);
    log.borrow_mut().clear();
    src.fire();
    lp.settle();
    assert!(log.borrow().is_empty(), "dropped subscriptions get nothing");
}

#[test]
fn b4_listener_order_add_remove_and_drop_inside_a_delivery() {
    subscription_rules::<ManualLoop, Broadcaster<i32>>();
    subscription_rules::<EventLoop, Broadcaster<i32>>();
}

#[test]
fn b5_action_listeners_follow_the_same_subscription_rules() {
    subscription_rules::<ManualLoop, ActionBroadcaster>();
    subscription_rules::<EventLoop, ActionBroadcaster>();
}

fn cross_thread_send<D: Driver>() {
    let lp = D::create();
    let b = Arc::new(Broadcaster::new(lp.task_sender()));
    let log: Log<(char, u32)> = Rc::default();
    let _s = lp.token(|mt| b.subscribe(mt, logger(&log, 'a')));
    let sender = b.clone();
    thread::spawn(move || (0..1000).for_each(|i| sender.send(i)))
        .join()
        .unwrap();
    lp.settle();
    // However the sends interleaved with deliveries, the last value always arrives last.
    let log = log.borrow();
    assert!(!log.is_empty() && log.len() <= 1000);
    assert_eq!(log.last(), Some(&('a', 999)));
    assert!(log.windows(2).all(|w| w[0].1 < w[1].1));
}

#[test]
fn b4_send_from_another_thread_delivers_the_last_value() {
    cross_thread_send::<ManualLoop>();
    cross_thread_send::<EventLoop>();
}

fn every_action_in_order<D: Driver>() {
    let lp = D::create();
    let b = Arc::new(ActionBroadcaster::new(lp.task_sender()));
    let log: Log<String> = Rc::default();
    let l = log.clone();
    b.send_action_message("before subscribing");
    let _s = lp.token(|mt| b.subscribe(mt, move |_, m| l.borrow_mut().push(m.to_owned())));
    let workers: Vec<_> = (0..2)
        .map(|k| {
            let b = b.clone();
            thread::spawn(move || (0..500).for_each(|i| b.send_action_message(format!("{k}:{i}"))))
        })
        .collect();
    workers.into_iter().for_each(|w| w.join().unwrap());
    lp.settle();
    let log = log.borrow();
    // Subscribed when it was delivered, so it gets the message sent before it subscribed.
    assert_eq!(log[0], "before subscribing");
    assert_eq!(log.len(), 1001, "no coalescing");
    for k in 0..2 {
        let mine: Vec<String> = log
            .iter()
            .filter(|m| m.starts_with(&format!("{k}:")))
            .cloned()
            .collect();
        let sent: Vec<String> = (0..500).map(|i| format!("{k}:{i}")).collect();
        assert_eq!(mine, sent, "one thread's messages arrive in send order");
    }
}

#[test]
fn b5_every_action_message_is_delivered_in_send_order_from_any_thread() {
    every_action_in_order::<ManualLoop>();
    every_action_in_order::<EventLoop>();
}

fn dropping_action_broadcaster<D: Driver>() {
    let lp = D::create();
    let b = ActionBroadcaster::new(lp.task_sender());
    let log: Log<String> = Rc::default();
    let l = log.clone();
    let _s = lp.token(|mt| b.subscribe(mt, move |_, m| l.borrow_mut().push(m.to_owned())));
    b.send_action_message("lost");
    drop(b);
    lp.settle();
    assert!(log.borrow().is_empty());
}

#[test]
fn b5_dropping_the_action_broadcaster_drops_undelivered_messages() {
    dropping_action_broadcaster::<ManualLoop>();
    dropping_action_broadcaster::<EventLoop>();
}

fn timer_updater_broadcaster_chain<D: Driver>() {
    let lp = D::create();
    let b = Arc::new(Broadcaster::new(lp.task_sender()));
    let log: Log<(char, u32)> = Rc::default();
    let _s = lp.token(|mt| b.subscribe(mt, logger(&log, 'a')));
    // A worker thread's trigger reaches the updater, which broadcasts; a timer stops it all.
    let bb = b.clone();
    let up = Arc::new(Updater::new(lp.task_sender(), move |_| bb.send(7)));
    let u = up.clone();
    thread::spawn(move || (0..100).for_each(|_| u.trigger()))
        .join()
        .unwrap();
    let done = Rc::new(std::cell::Cell::new(false));
    let d = done.clone();
    let t = Timer::new(move |_| d.set(true));
    lp.token(|mt| t.start(&lp, mt, ms(20)));
    while !done.get() {
        lp.pass_time(ms(5));
    }
    lp.token(|mt| t.stop(mt));
    lp.settle();
    assert_eq!(*log.borrow(), [('a', 7)]);
}

#[test]
fn b6_timer_updater_and_broadcaster_work_together_on_both_loops() {
    timer_updater_broadcaster_chain::<ManualLoop>();
    timer_updater_broadcaster_chain::<EventLoop>();
}

#[test]
fn b7_the_migration_page_maps_every_juce_class() {
    let page = include_str!("../../../../docs/migration/timers-and-broadcasters.md");
    let table: Vec<&str> = page.lines().filter(|l| l.starts_with("| `")).collect();
    for juce in [
        "Timer",
        "MultiTimer",
        "TimedCallback",
        "Timer::callAfterDelay",
        "AsyncUpdater",
        "LockingAsyncUpdater",
        "ChangeBroadcaster",
        "ChangeListener",
        "ActionBroadcaster",
        "ActionListener",
    ] {
        let row = format!("`{juce}");
        assert!(
            table.iter().any(|l| l.starts_with(&format!("| {row}"))),
            "{juce} has no row"
        );
    }
    assert!(page.contains("Coalescer"));
    assert!(page.contains("## Why a Syrp timer needs a loop and a token"));
}
