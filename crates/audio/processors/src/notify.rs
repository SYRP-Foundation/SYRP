// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Telling the message thread what changed.
//!
//! The audio thread and other writers leave marks in [`ChangeFlags`]; a [`ProcessorNotifier`]
//! on the message thread collects them and calls the listeners.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use syrp_loop_api::MessageThread;
use syrp_plugin_api::{
    GesturePhase, ParamGestures, ParamIndex, Params, PluginError, Processor, Tail,
};

use crate::ProcessorRuntime;

/// Bits for the details that have no value to compare.
pub(crate) struct Details;

impl Details {
    pub(crate) const LAYOUT: u8 = 1;
    pub(crate) const NAME: u8 = 2;
}

/// What has changed since the last dispatch, shared by every thread.
#[derive(Debug)]
pub(crate) struct ChangeFlags {
    /// One bit per parameter.
    dirty: Box<[AtomicU64]>,
    details: AtomicU8,
    latency: AtomicU32,
    tail: AtomicU64,
    /// Whether a notifier exists. Gestures are recorded only then, so that they do not pile up.
    has_notifier: AtomicBool,
    /// Gesture ends, in order. Never touched by the audio thread.
    gestures: Mutex<Vec<(ParamIndex, GesturePhase)>>,
}

fn encode_tail(tail: Tail) -> u64 {
    match tail {
        Tail::None => 0,
        Tail::Samples(n) => n.saturating_add(1).min(u64::MAX - 1),
        _ => u64::MAX,
    }
}

fn decode_tail(bits: u64) -> Tail {
    match bits {
        0 => Tail::None,
        u64::MAX => Tail::Infinite,
        n => Tail::Samples(n - 1),
    }
}

impl ChangeFlags {
    pub(crate) fn new<P: Processor + ?Sized>(
        params: usize,
        processor: &P,
    ) -> Result<Self, PluginError> {
        let mut dirty = Vec::new();
        let words = params.div_ceil(64);
        let reserved = dirty.try_reserve_exact(words);
        reserved.map_err(|_| PluginError::AllocationFailed)?;
        dirty.resize_with(words, AtomicU64::default);
        Ok(Self {
            dirty: dirty.into_boxed_slice(),
            details: AtomicU8::new(0),
            latency: AtomicU32::new(processor.latency_samples()),
            tail: AtomicU64::new(encode_tail(processor.tail())),
            has_notifier: AtomicBool::new(false),
            gestures: Mutex::default(),
        })
    }

    /// Stores a parameter value, and marks it if it is a new one. RT-safe.
    pub(crate) fn store(&self, params: &Params, index: ParamIndex, value: f32) {
        if params.get(index) != value {
            params.set(index, value);
            self.mark(index);
        }
    }

    /// `Release` pairs with the `Acquire` in `take`, so whoever sees the mark sees the value.
    fn mark(&self, index: ParamIndex) {
        let i = index.as_usize();
        if let Some(word) = self.dirty.get(i / 64) {
            word.fetch_or(1 << (i % 64), Ordering::Release);
        }
    }

    fn take(&self, index: usize) -> bool {
        let bit = 1 << (index % 64);
        let word = &self.dirty[index / 64];
        // The plain load keeps the usual case, no mark, free of contention.
        word.load(Ordering::Relaxed) & bit != 0
            && word.fetch_and(!bit, Ordering::Acquire) & bit != 0
    }

    /// Notes the processor's latency and tail. RT-safe.
    pub(crate) fn publish<P: Processor + ?Sized>(&self, processor: &P) {
        self.latency
            .store(processor.latency_samples(), Ordering::Relaxed);
        self.tail
            .store(encode_tail(processor.tail()), Ordering::Relaxed);
    }

    pub(crate) fn flag_details(&self, bits: u8) {
        self.details.fetch_or(bits, Ordering::Relaxed);
    }

    fn gestures(&self) -> MutexGuard<'_, Vec<(ParamIndex, GesturePhase)>> {
        self.gestures.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl ParamGestures for ChangeFlags {
    fn edited(&self, index: ParamIndex, phase: GesturePhase, _: f32) {
        if phase == GesturePhase::Change {
            self.mark(index);
        } else if self.has_notifier.load(Ordering::Relaxed) {
            self.gestures().push((index, phase));
        }
    }
}

/// Which details of a processor changed, for [`ProcessorListener::details_changed`].
/// ```
/// # fn f(change: &syrp_processors::DetailsChange) {
/// if let Some(samples) = change.latency() { println!("latency is now {samples}"); }
/// # }
/// ```
#[doc(alias = "ChangeDetails")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetailsChange {
    latency: Option<u32>,
    tail: Option<Tail>,
    flags: u8,
}

impl DetailsChange {
    /// The new latency in samples, if it changed.
    /// ```
    /// # fn f(change: &syrp_processors::DetailsChange) -> Option<u32> { change.latency() }
    /// ```
    #[must_use]
    pub fn latency(&self) -> Option<u32> {
        self.latency
    }

    /// The new tail, if it changed.
    /// ```
    /// # fn f(change: &syrp_processors::DetailsChange) -> Option<syrp_plugin_api::Tail> { change.tail() }
    /// ```
    #[must_use]
    pub fn tail(&self) -> Option<Tail> {
        self.tail
    }

    /// Whether the bus layout changed.
    /// ```
    /// # fn f(change: &syrp_processors::DetailsChange) -> bool { change.layout() }
    /// ```
    #[must_use]
    pub fn layout(&self) -> bool {
        self.flags & Details::LAYOUT != 0
    }

    /// Whether the name changed.
    /// ```
    /// # fn f(change: &syrp_processors::DetailsChange) -> bool { change.name() }
    /// ```
    #[must_use]
    pub fn name(&self) -> bool {
        self.flags & Details::NAME != 0
    }
}

/// Hears about changes to a processor, on the message thread. Every method does nothing by
/// default.
///
/// JUCE calls its listeners at once, on whatever thread made the change. These are called later,
/// from [`ProcessorNotifier::dispatch_changes`], so they may take their time.
/// ```
/// use syrp_loop_api::MessageThread;
/// use syrp_plugin_api::ParamIndex;
/// struct Print;
/// impl syrp_processors::ProcessorListener for Print {
///     fn param_changed(&mut self, _: &MessageThread<'_>, index: ParamIndex, value: f32) {
///         println!("parameter {} is {value}", index.get());
///     }
/// }
/// ```
#[doc(alias = "AudioProcessorListener")]
#[doc(alias = "AudioProcessorParameter::Listener")]
pub trait ProcessorListener {
    /// Parameter `index` changed; `value` is its latest plain value, however many changes led
    /// there.
    /// ```
    /// # fn f(l: &mut dyn syrp_processors::ProcessorListener, mt: &syrp_loop_api::MessageThread<'_>, i: syrp_plugin_api::ParamIndex) {
    /// l.param_changed(mt, i, 0.5);
    /// # }
    /// ```
    #[doc(alias = "audioProcessorParameterChanged")]
    fn param_changed(&mut self, mt: &MessageThread<'_>, index: ParamIndex, value: f32) {
        let _ = (mt, index, value);
    }

    /// The user started to change parameter `index`, for example by pressing a slider.
    /// ```
    /// # fn f(l: &mut dyn syrp_processors::ProcessorListener, mt: &syrp_loop_api::MessageThread<'_>, i: syrp_plugin_api::ParamIndex) {
    /// l.gesture_began(mt, i);
    /// # }
    /// ```
    #[doc(alias = "audioProcessorParameterChangeGestureBegin")]
    fn gesture_began(&mut self, mt: &MessageThread<'_>, index: ParamIndex) {
        let _ = (mt, index);
    }

    /// The user finished changing parameter `index`. Its last change has been reported.
    /// ```
    /// # fn f(l: &mut dyn syrp_processors::ProcessorListener, mt: &syrp_loop_api::MessageThread<'_>, i: syrp_plugin_api::ParamIndex) {
    /// l.gesture_ended(mt, i);
    /// # }
    /// ```
    #[doc(alias = "audioProcessorParameterChangeGestureEnd")]
    fn gesture_ended(&mut self, mt: &MessageThread<'_>, index: ParamIndex) {
        let _ = (mt, index);
    }

    /// Something other than a parameter changed.
    /// ```
    /// # fn f(l: &mut dyn syrp_processors::ProcessorListener, mt: &syrp_loop_api::MessageThread<'_>, d: &syrp_processors::DetailsChange) {
    /// l.details_changed(mt, d);
    /// # }
    /// ```
    #[doc(alias = "audioProcessorChanged")]
    fn details_changed(&mut self, mt: &MessageThread<'_>, change: &DetailsChange) {
        let _ = (mt, change);
    }
}

/// Names a listener for [`ProcessorNotifier::remove_listener`].
/// ```
/// # fn f(notifier: &syrp_processors::ProcessorNotifier, mt: &syrp_loop_api::MessageThread<'_>, id: syrp_processors::ListenerId) {
/// notifier.remove_listener(mt, id);
/// # }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ListenerId(u64);

type SharedListener = Rc<RefCell<dyn ProcessorListener>>;

/// The message-thread end of a runtime's change reports, from [`ProcessorRuntime::notifier`].
///
/// It works wherever the runtime is, on the audio thread included. Call
/// [`dispatch_changes`](Self::dispatch_changes) regularly, for example from a timer.
/// ```
/// use std::{cell::RefCell, rc::Rc};
/// use syrp_loop_api::{ManualLoop, MessageThread};
/// # use syrp_audio_api::ProcessConfig;
/// use syrp_plugin_api::*;
/// use syrp_processors::{BoolParam, ProcessorListener, ProcessorRuntime};
/// # struct P;
/// impl Processor for P {
///     fn register_params(&mut self, layout: &mut ParamLayout) -> Result<(), PluginError> {
///         BoolParam::new("mute", "Mute").register(layout).map(drop)
///     }
/// #   fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {}
///     // ...
/// }
/// struct Log(Rc<RefCell<Vec<f32>>>);
/// impl ProcessorListener for Log {
///     fn param_changed(&mut self, _: &MessageThread<'_>, _: ParamIndex, value: f32) {
///         self.0.borrow_mut().push(value);
///     }
/// }
/// ManualLoop::new().with_token(|mt| {
///     let runtime = ProcessorRuntime::new(P).unwrap();
///     let notifier = runtime.notifier(mt).unwrap();
///     let seen = Rc::new(RefCell::new(Vec::new()));
///     notifier.add_listener(mt, Log(seen.clone()));
///     runtime.handles().set(ParamIndex::new(0), 1.0);
///     notifier.dispatch_changes(mt);
///     assert_eq!(*seen.borrow(), [1.0]);
/// });
/// ```
pub struct ProcessorNotifier {
    flags: Arc<ChangeFlags>,
    params: Arc<Params>,
    listeners: RefCell<Vec<(ListenerId, SharedListener)>>,
    next_id: Cell<u64>,
    dispatching: Cell<bool>,
    /// What the listeners know.
    values: RefCell<Vec<f32>>,
    latency: Cell<u32>,
    tail: Cell<u64>,
}

impl<P: Processor + ?Sized> ProcessorRuntime<P> {
    /// The object that reports this runtime's changes on the message thread. It reports what
    /// changes from now on.
    ///
    /// Each change is reported once, so there is one notifier at a time: this returns `None`
    /// until the last one is dropped.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// syrp_loop_api::ManualLoop::new().with_token(|mt| {
    ///     let runtime = syrp_processors::ProcessorRuntime::new(P).unwrap();
    ///     let notifier = runtime.notifier(mt).unwrap();
    ///     assert!(runtime.notifier(mt).is_none());
    /// });
    /// ```
    #[must_use]
    pub fn notifier(&self, _: &MessageThread<'_>) -> Option<ProcessorNotifier> {
        let flags = Arc::clone(&self.changes);
        if flags.has_notifier.swap(true, Ordering::Relaxed) {
            return None;
        }
        flags.publish(self.processor());
        flags.details.store(0, Ordering::Relaxed);
        for word in &flags.dirty {
            word.store(0, Ordering::Relaxed);
        }
        let params = Arc::clone(&self.params);
        let indices = 0..self.param_layout.len() as u32;
        let values = indices.map(|i| params.get(ParamIndex::new(i))).collect();
        Some(ProcessorNotifier {
            latency: Cell::new(flags.latency.load(Ordering::Relaxed)),
            tail: Cell::new(flags.tail.load(Ordering::Relaxed)),
            flags,
            params,
            listeners: RefCell::default(),
            next_id: Cell::new(0),
            dispatching: Cell::new(false),
            values: RefCell::new(values),
        })
    }
}

impl ProcessorNotifier {
    /// Adds a listener. Added by a listener during a dispatch, it starts with the next one.
    /// ```
    /// # fn f(notifier: &syrp_processors::ProcessorNotifier, mt: &syrp_loop_api::MessageThread<'_>, view: impl syrp_processors::ProcessorListener + 'static) {
    /// let id = notifier.add_listener(mt, view);
    /// # }
    /// ```
    #[doc(alias = "addListener")]
    pub fn add_listener(
        &self,
        _: &MessageThread<'_>,
        listener: impl ProcessorListener + 'static,
    ) -> ListenerId {
        let id = ListenerId(self.next_id.get());
        self.next_id.set(id.0 + 1);
        let listener = Rc::new(RefCell::new(listener));
        self.listeners.borrow_mut().push((id, listener));
        id
    }

    /// Removes a listener, and returns whether it was there. Removed during a dispatch, it
    /// still hears the rest of that one.
    /// ```
    /// # fn f(notifier: &syrp_processors::ProcessorNotifier, mt: &syrp_loop_api::MessageThread<'_>, id: syrp_processors::ListenerId) {
    /// assert!(notifier.remove_listener(mt, id));
    /// assert!(!notifier.remove_listener(mt, id));
    /// # }
    /// ```
    #[doc(alias = "removeListener")]
    pub fn remove_listener(&self, _: &MessageThread<'_>, id: ListenerId) -> bool {
        let mut listeners = self.listeners.borrow_mut();
        let at = listeners.iter().position(|(other, _)| *other == id);
        let removed = at.map(|at| listeners.remove(at));
        // Dropping the listener can run code that comes back here.
        drop(listeners);
        removed.is_some()
    }

    /// Tells the listeners what changed since the last call.
    ///
    /// Gestures come first, in order, with the parameter's latest value reported before a
    /// gesture ends. Then come the other changed parameters by index, each once with its latest
    /// value, and last the details. Values written to [`Params`] directly are noticed too, unless
    /// they are back at the reported value by now. Changes made by listeners are reported by
    /// the next call; a call from within a listener does nothing.
    /// ```
    /// # fn f(notifier: &syrp_processors::ProcessorNotifier, mt: &syrp_loop_api::MessageThread<'_>) {
    /// notifier.dispatch_changes(mt);
    /// # }
    /// ```
    pub fn dispatch_changes(&self, mt: &MessageThread<'_>) {
        /// Allows dispatching again, also after a listener panicked.
        struct Done<'a>(&'a Cell<bool>);
        impl Drop for Done<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        if self.dispatching.replace(true) {
            return;
        }
        let _done = Done(&self.dispatching);
        let listeners: Vec<SharedListener> = {
            let current = self.listeners.borrow();
            current.iter().map(|(_, l)| Rc::clone(l)).collect()
        };
        let each = |call: &dyn Fn(&mut dyn ProcessorListener)| {
            for listener in &listeners {
                call(&mut *listener.borrow_mut());
            }
        };

        // Everything to report is collected before the first listener runs, so that what
        // listeners change waits for the next dispatch.
        let gestures = std::mem::take(&mut *self.flags.gestures());
        let mut changed: Vec<Option<f32>> = {
            let mut known = self.values.borrow_mut();
            let known = known.iter_mut().enumerate();
            known.map(|(i, known)| self.take_change(i, known)).collect()
        };
        let details = self.take_details();

        for (index, phase) in gestures {
            if phase == GesturePhase::Begin {
                each(&|l| l.gesture_began(mt, index));
                continue;
            }
            let change = changed.get_mut(index.as_usize()).and_then(Option::take);
            if let Some(value) = change {
                each(&|l| l.param_changed(mt, index, value));
            }
            each(&|l| l.gesture_ended(mt, index));
        }
        for (i, value) in (0..).zip(changed) {
            if let Some(value) = value {
                each(&|l| l.param_changed(mt, ParamIndex::new(i), value));
            }
        }
        if let Some(change) = details {
            each(&|l| l.details_changed(mt, &change));
        }
    }

    /// Parameter `index`'s value if it was marked or differs from the `known` one.
    fn take_change(&self, index: usize, known: &mut f32) -> Option<f32> {
        let marked = self.flags.take(index);
        let value = self.params.get(ParamIndex::new(index as u32));
        // By bits, so that a NaN does not count as new every time.
        if !marked && value.to_bits() == known.to_bits() {
            return None;
        }
        *known = value;
        Some(value)
    }

    fn take_details(&self) -> Option<DetailsChange> {
        let latency = self.flags.latency.load(Ordering::Relaxed);
        let tail = self.flags.tail.load(Ordering::Relaxed);
        let change = DetailsChange {
            latency: (self.latency.replace(latency) != latency).then_some(latency),
            tail: (self.tail.replace(tail) != tail).then(|| decode_tail(tail)),
            flags: self.flags.details.swap(0, Ordering::Relaxed),
        };
        let any = change.latency.is_some() || change.tail.is_some() || change.flags != 0;
        any.then_some(change)
    }
}

impl Drop for ProcessorNotifier {
    fn drop(&mut self) {
        self.flags.has_notifier.store(false, Ordering::Relaxed);
        self.flags.gestures().clear();
    }
}

impl fmt::Debug for ProcessorNotifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProcessorNotifier")
            .field("listeners", &self.listeners.borrow().len())
            .finish_non_exhaustive()
    }
}
