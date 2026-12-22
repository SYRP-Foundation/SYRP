// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `Broadcaster<T>` and `ActionBroadcaster` (B4, B5).
//!
//! Listeners are message-thread closures and need not be `Send`, yet the broadcasters are
//! `Send + Sync` so any thread can send. The two meet through a thread-local registry on the
//! message thread: a broadcaster holds only a key, its posted tasks carry the key, and the
//! listener lists live in the registry (weakly) and in their `Subscription`s (strongly).

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use syrp_loop_api::{MessageThread, Task, TaskSender};

type Listener<T> = Box<dyn FnMut(&MessageThread<'_>, &T)>;

thread_local! {
    static REGISTRY: RefCell<HashMap<u64, Weak<dyn Any>>> = RefCell::new(HashMap::new());
}

static NEXT_KEY: AtomicU64 = AtomicU64::new(1);

/// One broadcaster's listeners on its message thread, in subscription order. A listener's
/// closure is `None` while it runs.
struct List<T> {
    key: u64,
    next_id: Cell<u64>,
    entries: RefCell<Vec<(u64, Option<Listener<T>>)>>,
}

impl<T> Drop for List<T> {
    fn drop(&mut self) {
        let key = self.key;
        // Another registry user may be mid-borrow; a stale weak entry is harmless.
        let _ = REGISTRY.try_with(|r| r.try_borrow_mut().map(|mut r| r.remove(&key)));
    }
}

trait Unsubscribe {
    fn unsubscribe(&self, id: u64);
}

impl<T> Unsubscribe for List<T> {
    fn unsubscribe(&self, id: u64) {
        let removed = {
            let mut entries = self.entries.borrow_mut();
            let index = entries.iter().position(|(i, _)| *i == id);
            index.map(|i| entries.remove(i))
        };
        drop(removed); // a listener's captures may drop other subscriptions
    }
}

/// Keeps a listener subscribed; dropping it unsubscribes at once, also from inside the
/// listener's own callback. `!Send`: it lives on the message thread.
/// ```
/// use syrp_events::Broadcaster;
/// use syrp_loop_api::{ManualLoop, MessageLoop};
/// let lp = ManualLoop::new();
/// let b = Broadcaster::<u32>::new(lp.task_sender());
/// let sub = lp.with_token(|mt| b.subscribe(mt, |_mt, v| println!("{v}")));
/// drop(sub);
/// ```
#[doc(alias = "removeChangeListener")]
#[doc(alias = "removeActionListener")]
#[must_use = "dropping the subscription unsubscribes at once"]
pub struct Subscription {
    list: Rc<dyn Unsubscribe>,
    id: u64,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.list.unsubscribe(self.id);
    }
}

/// What both broadcasters share: a registry key and the loop to post deliveries to.
struct Hub {
    key: u64,
    sender: TaskSender,
}

impl Hub {
    fn new(sender: TaskSender) -> Self {
        let key = NEXT_KEY.fetch_add(1, Ordering::Relaxed);
        Hub { key, sender }
    }

    fn check_thread(&self) {
        assert!(
            self.sender.is_message_thread(),
            "a broadcaster's listeners live on its own loop's message thread"
        );
    }

    fn list<T: 'static>(&self) -> Option<Rc<List<T>>> {
        let any = REGISTRY.with(|r| r.borrow().get(&self.key).and_then(Weak::upgrade))?;
        any.downcast().ok()
    }

    fn subscribe<T: 'static>(&self, listener: Listener<T>) -> Subscription {
        self.check_thread();
        let list = self.list::<T>().unwrap_or_else(|| {
            let list = Rc::new(List::<T> {
                key: self.key,
                next_id: Cell::new(0),
                entries: RefCell::new(Vec::new()),
            });
            let any: Rc<dyn Any> = list.clone();
            REGISTRY.with(|r| r.borrow_mut().insert(self.key, Rc::downgrade(&any)));
            list
        });
        let id = list.next_id.get();
        list.next_id.set(id + 1);
        list.entries.borrow_mut().push((id, Some(listener)));
        Subscription { list, id }
    }

    /// Calls the listeners subscribed when the delivery starts, skipping any removed meanwhile.
    fn deliver<T: 'static>(&self, mt: &MessageThread<'_>, value: &T) {
        let Some(list) = self.list::<T>() else { return };
        let ids: Vec<u64> = list.entries.borrow().iter().map(|(id, _)| *id).collect();
        for id in ids {
            let taken = {
                let mut entries = list.entries.borrow_mut();
                let entry = entries.iter_mut().find(|(i, _)| *i == id);
                entry.and_then(|(_, f)| f.take())
            };
            let Some(mut f) = taken else { continue };
            f(mt, value);
            let mut entries = list.entries.borrow_mut();
            match entries.iter_mut().find(|(i, _)| *i == id) {
                Some((_, slot)) => *slot = Some(f),
                None => {
                    drop(entries); // unsubscribed inside its callback
                    drop(f);
                }
            }
        }
    }
}

struct Pending<T> {
    value: Option<T>,
    posted: bool,
}

struct Shared<T> {
    hub: Hub,
    pending: Mutex<Pending<T>>,
}

impl<T> Shared<T> {
    fn take(&self) -> Option<T> {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        pending.value.take()
    }
}

/// Sends values to message-thread listeners, coalescing asynchronous sends (JUCE's
/// `ChangeBroadcaster` and `ChangeListener`; `Broadcaster<()>` is the plain one).
///
/// [`send`](Broadcaster::send) works from any thread (the broadcaster is `Send + Sync`) and
/// never calls a listener inline: several sends before the delivery deliver once, with the last
/// value. Listeners run in subscription order; one added during a delivery misses it, one
/// removed during it is not called after its removal, and a listener may drop its own
/// [`Subscription`]. A listener whose delivery is already running is skipped by a nested
/// delivery. Dropping the broadcaster cancels a pending delivery.
/// ```
/// use std::cell::RefCell;
/// use std::rc::Rc;
/// use syrp_events::Broadcaster;
/// use syrp_loop_api::{ManualLoop, MessageLoop};
/// let lp = ManualLoop::new();
/// let b = Broadcaster::new(lp.task_sender());
/// let got = Rc::new(RefCell::new(Vec::new()));
/// let g = got.clone();
/// let _sub = lp.with_token(|mt| b.subscribe(mt, move |_mt, v: &i32| g.borrow_mut().push(*v)));
/// (b.send(1), b.send(2), b.send(3));
/// lp.run_until_idle().unwrap();
/// assert_eq!(*got.borrow(), [3]);
/// ```
#[doc(alias = "ChangeBroadcaster")]
#[doc(alias = "ChangeListener")]
pub struct Broadcaster<T: Clone + Send + 'static> {
    shared: Arc<Shared<T>>,
}

/// JUCE's plain `ChangeBroadcaster`: a [`Broadcaster`] of `()`.
/// ```
/// use syrp_events::ChangeBroadcaster;
/// use syrp_loop_api::{ManualLoop, MessageLoop};
/// let lp = ManualLoop::new();
/// let b = ChangeBroadcaster::new(lp.task_sender());
/// b.send(());
/// assert_eq!(lp.pending_tasks(), 1);
/// ```
pub type ChangeBroadcaster = Broadcaster<()>;

impl<T: Clone + Send + 'static> Broadcaster<T> {
    /// A broadcaster that delivers on the loop `sender` posts to.
    /// ```
    /// # use syrp_events::Broadcaster; use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let _b = Broadcaster::<String>::new(ManualLoop::new().task_sender());
    /// ```
    pub fn new(sender: TaskSender) -> Self {
        let pending = Mutex::new(Pending {
            value: None,
            posted: false,
        });
        let hub = Hub::new(sender);
        Broadcaster {
            shared: Arc::new(Shared { hub, pending }),
        }
    }

    /// Subscribes `listener`, called on the message thread for each delivery until the
    /// returned [`Subscription`] is dropped.
    ///
    /// # Panics
    /// If called on another thread than the broadcaster's loop's message thread (a token
    /// from a different loop).
    /// ```
    /// # use syrp_events::Broadcaster; use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let lp = ManualLoop::new();
    /// let b = Broadcaster::<u8>::new(lp.task_sender());
    /// let _sub = lp.with_token(|mt| b.subscribe(mt, |_mt, _v| {}));
    /// ```
    #[doc(alias = "addChangeListener")]
    pub fn subscribe(
        &self,
        _mt: &MessageThread<'_>,
        listener: impl FnMut(&MessageThread<'_>, &T) + 'static,
    ) -> Subscription {
        self.shared.hub.subscribe(Box::new(listener))
    }

    /// Queues `value` for an asynchronous delivery. Any thread; coalesces with other sends
    /// made before the delivery runs, keeping the last value.
    /// ```
    /// # use syrp_events::Broadcaster; use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let lp = ManualLoop::new();
    /// let b = Broadcaster::new(lp.task_sender());
    /// (b.send(1), b.send(2));
    /// assert_eq!(lp.pending_tasks(), 1);
    /// ```
    #[doc(alias = "sendChangeMessage")]
    pub fn send(&self, value: T) {
        let post = {
            let mut pending = (self.shared.pending.lock()).unwrap_or_else(PoisonError::into_inner);
            pending.value = Some(value);
            !std::mem::replace(&mut pending.posted, true)
        };
        if !post {
            return;
        }
        let weak = Arc::downgrade(&self.shared);
        self.shared.hub.sender.post(Task::new(move |mt| {
            let Some(shared) = weak.upgrade() else { return };
            let value = {
                let mut pending = shared
                    .pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                pending.posted = false;
                pending.value.take()
            };
            if let Some(value) = value {
                shared.hub.deliver(mt, &value);
            }
        }));
    }

    /// Delivers `value` to the listeners now, synchronously. A pending asynchronous value
    /// stays pending (Syrp's choice; the JUCE documentation does not say).
    /// ```
    /// # use std::cell::Cell; use std::rc::Rc;
    /// # use syrp_events::Broadcaster; use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let lp = ManualLoop::new();
    /// let b = Broadcaster::new(lp.task_sender());
    /// let got = Rc::new(Cell::new(0));
    /// let g = got.clone();
    /// let _sub = lp.with_token(|mt| b.subscribe(mt, move |_mt, v| g.set(*v)));
    /// lp.with_token(|mt| b.send_now(mt, 7));
    /// assert_eq!(got.get(), 7);
    /// ```
    #[doc(alias = "sendSynchronousChangeMessage")]
    pub fn send_now(&self, mt: &MessageThread<'_>, value: T) {
        self.shared.hub.check_thread();
        self.shared.hub.deliver(mt, &value);
    }

    /// Delivers a pending asynchronous value now, if there is one; its queued task then does
    /// nothing.
    /// ```
    /// # use std::cell::Cell; use std::rc::Rc;
    /// # use syrp_events::Broadcaster; use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let lp = ManualLoop::new();
    /// let b = Broadcaster::new(lp.task_sender());
    /// let got = Rc::new(Cell::new(0));
    /// let g = got.clone();
    /// let _sub = lp.with_token(|mt| b.subscribe(mt, move |_mt, v| g.set(*v)));
    /// b.send(5);
    /// lp.with_token(|mt| b.dispatch_pending(mt));
    /// assert_eq!(got.get(), 5);
    /// ```
    #[doc(alias = "dispatchPendingMessages")]
    pub fn dispatch_pending(&self, mt: &MessageThread<'_>) {
        self.shared.hub.check_thread();
        if let Some(value) = self.shared.take() {
            self.shared.hub.deliver(mt, &value);
        }
    }
}

/// Sends string messages to message-thread listeners, every one in send order, with no
/// coalescing (JUCE's `ActionBroadcaster` and `ActionListener`).
///
/// [`send_action_message`](ActionBroadcaster::send_action_message) works from any thread.
/// Each message is delivered asynchronously to the listeners subscribed when it is delivered,
/// with the subscription rules of [`Broadcaster`]. Dropping the broadcaster drops messages
/// not yet delivered.
/// ```
/// use std::cell::RefCell;
/// use std::rc::Rc;
/// use syrp_events::ActionBroadcaster;
/// use syrp_loop_api::{ManualLoop, MessageLoop};
/// let lp = ManualLoop::new();
/// let b = ActionBroadcaster::new(lp.task_sender());
/// let got = Rc::new(RefCell::new(Vec::new()));
/// let g = got.clone();
/// let _sub = lp.with_token(|mt| b.subscribe(mt, move |_mt, m| g.borrow_mut().push(m.to_owned())));
/// (b.send_action_message("a"), b.send_action_message("b"));
/// lp.run_until_idle().unwrap();
/// assert_eq!(*got.borrow(), ["a", "b"]);
/// ```
#[doc(alias = "ActionListener")]
pub struct ActionBroadcaster {
    hub: Arc<Hub>,
}

impl ActionBroadcaster {
    /// A broadcaster that delivers on the loop `sender` posts to.
    /// ```
    /// # use syrp_events::ActionBroadcaster; use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let _b = ActionBroadcaster::new(ManualLoop::new().task_sender());
    /// ```
    pub fn new(sender: TaskSender) -> Self {
        ActionBroadcaster {
            hub: Arc::new(Hub::new(sender)),
        }
    }

    /// Subscribes `listener` until the returned [`Subscription`] is dropped.
    ///
    /// # Panics
    /// If called on another thread than the broadcaster's loop's message thread.
    /// ```
    /// # use syrp_events::ActionBroadcaster; use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let lp = ManualLoop::new();
    /// let b = ActionBroadcaster::new(lp.task_sender());
    /// let _sub = lp.with_token(|mt| b.subscribe(mt, |_mt, message| println!("{message}")));
    /// ```
    #[doc(alias = "addActionListener")]
    pub fn subscribe(
        &self,
        _mt: &MessageThread<'_>,
        mut listener: impl FnMut(&MessageThread<'_>, &str) + 'static,
    ) -> Subscription {
        let listener: Listener<String> = Box::new(move |mt, message| listener(mt, message));
        self.hub.subscribe(listener)
    }

    /// Queues `message` for delivery. Any thread; never coalesces.
    /// ```
    /// # use syrp_events::ActionBroadcaster; use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let lp = ManualLoop::new();
    /// let b = ActionBroadcaster::new(lp.task_sender());
    /// (b.send_action_message("one"), b.send_action_message("two"));
    /// assert_eq!(lp.pending_tasks(), 2);
    /// ```
    #[doc(alias = "sendActionMessage")]
    pub fn send_action_message(&self, message: impl Into<String>) {
        let (weak, message) = (Arc::downgrade(&self.hub), message.into());
        self.hub.sender.post(Task::new(move |mt| {
            if let Some(hub) = weak.upgrade() {
                hub.deliver(mt, &message);
            }
        }));
    }
}
