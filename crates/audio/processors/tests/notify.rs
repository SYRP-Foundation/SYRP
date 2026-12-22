// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B8: change notification.

use std::cell::RefCell;
use std::rc::Rc;

use syrp_audio_api::{AudioBlockMut, BusLayout, ChannelSet, LayoutResponse, ProcessConfig};
use syrp_loop_api::{ManualLoop, MessageThread};
use syrp_plugin_api::{
    ParamChange, ParamChanges, ParamIndex, ParamLayout, ParamRange, Params, PluginError,
    PrepareCtx, ProcessIo, Processor, RtCtx, Tail,
};
use syrp_processors::{
    DetailsChange, EventIo, FloatParam, ListenerId, ProcessorListener, ProcessorNotifier,
    ProcessorRuntime,
};

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

/// 70 parameters, so that the dirty bits span two words.
#[derive(Default)]
struct Plugin {
    latency: u32,
    tail: Tail,
    /// Written to the last parameter by `process`, past the runtime.
    writes: Option<f32>,
}

const LAST: u32 = 69;

impl Processor for Plugin {
    fn register_params(&mut self, layout: &mut ParamLayout) -> Result<(), PluginError> {
        for i in 0..=LAST {
            let id = i.to_string();
            FloatParam::new(id, "P", ParamRange::new(0.0, 100.0)).register(layout)?;
        }
        Ok(())
    }

    fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> {
        self.latency = 32;
        Ok(())
    }

    fn process(&mut self, _: &mut ProcessIo<'_>, params: &Params, _: &mut RtCtx<'_>) {
        if let Some(value) = self.writes {
            params.set(ParamIndex::new(LAST), value);
            self.tail = Tail::Infinite;
        }
    }

    fn supports_layout(&self, _: &BusLayout) -> LayoutResponse {
        LayoutResponse::Accepted
    }

    fn latency_samples(&self) -> u32 {
        self.latency
    }

    fn tail(&self) -> Tail {
        self.tail
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Event {
    Param(u32, f32),
    Begin(u32),
    End(u32),
    Details(DetailsChange),
}

type Log = Rc<RefCell<Vec<Event>>>;

struct Recorder(Log);

impl ProcessorListener for Recorder {
    fn param_changed(&mut self, _: &MessageThread<'_>, index: ParamIndex, value: f32) {
        self.0.borrow_mut().push(Event::Param(index.get(), value));
    }

    fn gesture_began(&mut self, _: &MessageThread<'_>, index: ParamIndex) {
        self.0.borrow_mut().push(Event::Begin(index.get()));
    }

    fn gesture_ended(&mut self, _: &MessageThread<'_>, index: ParamIndex) {
        self.0.borrow_mut().push(Event::End(index.get()));
    }

    fn details_changed(&mut self, _: &MessageThread<'_>, change: &DetailsChange) {
        self.0.borrow_mut().push(Event::Details(*change));
    }
}

/// Runs `test` with a runtime, its notifier and a function that dispatches and returns what
/// one listener heard.
fn with_listener(
    test: impl FnOnce(&MessageThread<'_>, ProcessorRuntime<Plugin>, &dyn Fn() -> Vec<Event>),
) {
    ManualLoop::new().with_token(|mt| {
        let runtime = ProcessorRuntime::new(Plugin::default()).unwrap();
        let notifier = runtime.notifier(mt).unwrap();
        let log = Log::default();
        notifier.add_listener(mt, Recorder(log.clone()));
        test(mt, runtime, &|| {
            notifier.dispatch_changes(mt);
            log.take()
        });
    });
}

fn process(runtime: &mut ProcessorRuntime<Plugin>, edits: &[(u32, f32)]) {
    let mut changes = ParamChanges::with_capacity(edits.len()).unwrap();
    for &(index, value) in edits {
        changes
            .try_push(ParamChange::new(0, ParamIndex::new(index), value))
            .unwrap();
    }
    let audio = AudioBlockMut::new(&mut [], 2, 0, 0).unwrap();
    runtime
        .process_f32(audio, 2, EventIo::none(), &changes, None)
        .unwrap();
}

#[test]
fn b8_many_changes_in_a_block_notify_once_with_the_latest_value() {
    with_listener(|_, mut runtime, dispatch| {
        runtime
            .prepare(&ProcessConfig::new(48_000.0, 8).unwrap())
            .unwrap();
        dispatch();
        // The runtime is on the audio thread while the listeners are here.
        let runtime = std::thread::spawn(move || {
            process(&mut runtime, &[(64, 1.0), (3, 5.0), (64, 2.0), (3, 6.0)]);
            process(&mut runtime, &[(64, 4.0)]);
            runtime
        });
        let mut runtime = runtime.join().unwrap();
        assert_eq!(dispatch(), [Event::Param(3, 6.0), Event::Param(64, 4.0)]);
        assert_eq!(dispatch(), []);
        process(&mut runtime, &[(64, 4.0)]);
        assert_eq!(dispatch(), [], "the same value again is no change");
        process(&mut runtime, &[(64, 9.0), (64, 4.0)]);
        assert_eq!(dispatch(), [Event::Param(64, 4.0)], "there and back is one");
    });
}

#[test]
fn b8_gestures_enclose_the_value_change() {
    with_listener(|_, runtime, dispatch| {
        let handles = runtime.handles();
        let (a, b) = (ParamIndex::new(1), ParamIndex::new(0));
        handles.begin_gesture(a);
        handles.set(a, 10.0);
        handles.set(b, 3.0);
        handles.set(a, 20.0);
        assert_eq!(
            dispatch(),
            [Event::Begin(1), Event::Param(0, 3.0), Event::Param(1, 20.0)]
        );
        handles.set(a, 30.0);
        handles.set(b, 4.0);
        handles.end_gesture(a);
        assert_eq!(
            dispatch(),
            [Event::Param(1, 30.0), Event::End(1), Event::Param(0, 4.0)]
        );
    });
}

#[test]
fn b8_values_written_past_the_runtime_are_noticed() {
    with_listener(|_, mut runtime, dispatch| {
        runtime
            .prepare(&ProcessConfig::new(48_000.0, 8).unwrap())
            .unwrap();
        dispatch();
        runtime.processor_mut().writes = Some(f32::NAN);
        process(&mut runtime, &[]);
        assert!(matches!(dispatch()[..], [Event::Param(LAST, v), Event::Details(_)] if v.is_nan()));
        assert_eq!(dispatch(), [], "once, although NaN differs from itself");
    });
}

#[test]
fn b8_loaded_state_reaches_the_listeners() {
    with_listener(|_, mut runtime, dispatch| {
        let blob = runtime.save_state().unwrap();
        runtime.handles().set(ParamIndex::new(7), 1.0);
        dispatch();
        runtime.load_state(&blob).unwrap();
        assert_eq!(dispatch(), [Event::Param(7, 0.0)]);
    });
}

#[test]
fn b8_details_report_what_changed() {
    with_listener(|_, mut runtime, dispatch| {
        let details = |events: Vec<Event>| match events[..] {
            [Event::Details(d)] => (d.latency(), d.tail(), d.layout(), d.name()),
            _ => panic!("{events:?}"),
        };
        runtime
            .prepare(&ProcessConfig::new(48_000.0, 8).unwrap())
            .unwrap();
        assert_eq!(details(dispatch()), (Some(32), None, false, false));
        runtime
            .prepare(&ProcessConfig::new(96_000.0, 8).unwrap())
            .unwrap();
        assert_eq!(dispatch(), [], "prepared again, nothing new");
        for tail in [
            Tail::Samples(0),
            Tail::Samples(480),
            Tail::Infinite,
            Tail::None,
        ] {
            runtime.processor_mut().tail = tail;
            runtime.publish_details();
            assert_eq!(details(dispatch()), (None, Some(tail), false, false));
        }
        runtime.release();
        runtime.set_name("Synth");
        runtime
            .set_layout(&BusLayout::new().with_output("Out", ChannelSet::mono()))
            .unwrap();
        assert_eq!(details(dispatch()), (None, None, true, true));
        let same = runtime.layout().clone();
        runtime.set_layout(&same).unwrap();
        runtime.set_name("Synth");
        assert_eq!(dispatch(), []);
    });
}

/// On its first call, swaps itself for a `Recorder`, changes a parameter and dispatches.
struct Swapper {
    notifier: Rc<ProcessorNotifier>,
    me: Rc<RefCell<Option<ListenerId>>>,
    runtime: Rc<ProcessorRuntime<Plugin>>,
    log: Log,
    calls: u32,
}

impl ProcessorListener for Swapper {
    fn param_changed(&mut self, mt: &MessageThread<'_>, _: ParamIndex, _: f32) {
        self.calls += 1;
        if self.calls == 1 {
            let id = self.me.take().unwrap();
            assert!(self.notifier.remove_listener(mt, id));
            assert!(!self.notifier.remove_listener(mt, id));
            self.notifier.add_listener(mt, Recorder(self.log.clone()));
            self.runtime.handles().set(ParamIndex::new(2), 8.0);
            self.notifier.dispatch_changes(mt);
        }
        self.log.borrow_mut().push(Event::Begin(100 + self.calls));
    }
}

#[test]
fn b8_listeners_changed_during_a_dispatch_count_from_the_next() {
    ManualLoop::new().with_token(|mt| {
        let runtime = Rc::new(ProcessorRuntime::new(Plugin::default()).unwrap());
        let notifier = Rc::new(runtime.notifier(mt).unwrap());
        let (log, me) = (Log::default(), Rc::new(RefCell::new(None)));
        let swapper = Swapper {
            notifier: notifier.clone(),
            me: me.clone(),
            runtime: runtime.clone(),
            log: log.clone(),
            calls: 0,
        };
        *me.borrow_mut() = Some(notifier.add_listener(mt, swapper));
        runtime.handles().set(ParamIndex::new(0), 1.0);
        runtime.handles().set(ParamIndex::new(1), 1.0);
        notifier.dispatch_changes(mt);
        // Removed, yet it hears both changes; the new listener and the new change wait.
        assert_eq!(log.take(), [Event::Begin(101), Event::Begin(102)]);
        notifier.dispatch_changes(mt);
        assert_eq!(log.take(), [Event::Param(2, 8.0)]);
    });
}

#[test]
fn b8_one_notifier_at_a_time_starting_from_the_present() {
    ManualLoop::new().with_token(|mt| {
        let runtime = ProcessorRuntime::new(Plugin::default()).unwrap();
        let first = runtime.notifier(mt).unwrap();
        assert!(runtime.notifier(mt).is_none());
        runtime.handles().begin_gesture(ParamIndex::new(0));
        runtime.handles().set(ParamIndex::new(0), 1.0);
        drop(first);
        let second = runtime.notifier(mt).unwrap();
        let log = Log::default();
        second.add_listener(mt, Recorder(log.clone()));
        second.dispatch_changes(mt);
        assert_eq!(log.take(), []);
    });
}
