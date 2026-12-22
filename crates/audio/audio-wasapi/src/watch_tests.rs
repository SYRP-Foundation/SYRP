// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Tests of change notifications and lost devices over the mock backend, named after the
//! behaviours of WP-2.2-08.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_device_api::{
    AudioCallback, AudioDevice, AudioDeviceSetup, AudioDeviceType, ChannelMask, DeviceChange,
    DeviceChangeNotifier, DeviceError, DeviceId, DeviceRtCtx,
};
use syrp_loop_api::{ManualLoop, MessageLoop};

use crate::WasapiMode;
use crate::device::DeviceType;
use crate::endpoint::Flow;
use crate::mock::{Event, MockBackend, MockEndpoint};
use crate::watch::{EndpointEvent, Listener};

/// A device type over a microphone and speakers, with a notifier that records changes.
struct Fixture {
    ty: DeviceType<MockBackend>,
    main_loop: ManualLoop,
    seen: Arc<Mutex<Vec<DeviceChange>>>,
    listener: Arc<Mutex<Option<Listener>>>,
    unplugged: Arc<AtomicBool>,
}

impl Fixture {
    fn new() -> Self {
        let backend = MockBackend {
            endpoints: vec![
                MockEndpoint::new("speakers", Flow::Render),
                MockEndpoint::new("mic", Flow::Capture),
            ],
            ..MockBackend::default()
        };
        Fixture {
            listener: Arc::clone(&backend.listener),
            unplugged: Arc::clone(&backend.unplugged),
            ty: DeviceType::new(backend, WasapiMode::Shared),
            main_loop: ManualLoop::new(),
            seen: Arc::default(),
        }
    }

    fn notifier(&self) -> DeviceChangeNotifier {
        let seen = Arc::clone(&self.seen);
        DeviceChangeNotifier::new(self.main_loop.task_sender(), move |_, change| {
            seen.lock().unwrap().push(change.clone());
        })
    }

    fn tell(&self, event: EndpointEvent) {
        let listener = self.listener.lock().unwrap();
        listener.as_ref().expect("someone watches").tell(event);
    }

    /// Ends the watcher, which first handles every event told so far, and returns the changes.
    fn finish(&self) -> Vec<DeviceChange> {
        self.ty.set_change_notifier(None);
        assert!(self.seen.lock().unwrap().is_empty(), "notified inline");
        self.main_loop.run_until_idle().unwrap();
        std::mem::take(&mut *self.seen.lock().unwrap())
    }
}

fn id(name: &str) -> DeviceId {
    DeviceId::new(name)
}

#[test]
fn b5_one_unplug_and_replug_is_one_change_each() {
    let f = Fixture::new();
    f.ty.set_change_notifier(Some(f.notifier()));
    // Windows tells about the state and, when the driver goes too, about the removal.
    f.tell(EndpointEvent::Gone(id("speakers")));
    f.tell(EndpointEvent::Gone(id("speakers")));
    f.tell(EndpointEvent::DefaultRender);
    f.tell(EndpointEvent::Appeared(id("speakers")));
    f.tell(EndpointEvent::Active(id("speakers")));
    // The microphone was active all along.
    f.tell(EndpointEvent::Active(id("mic")));
    let expected = [
        DeviceChange::Removed(id("speakers")),
        DeviceChange::DefaultChanged,
        DeviceChange::Added(id("speakers")),
    ];
    assert_eq!(f.finish(), expected);
}

#[test]
fn b5_endpoints_that_were_never_active_are_not_reported() {
    let f = Fixture::new();
    f.ty.set_change_notifier(Some(f.notifier()));
    f.tell(EndpointEvent::Appeared(id("an unplugged jack")));
    f.tell(EndpointEvent::Gone(id("an unplugged jack")));
    assert_eq!(f.finish(), []);
}

#[test]
fn b5_only_the_installed_notifier_hears_changes() {
    let f = Fixture::new();
    let old = Arc::new(Mutex::new(0));
    let count = Arc::clone(&old);
    let sender = f.main_loop.task_sender();
    f.ty.set_change_notifier(Some(DeviceChangeNotifier::new(sender, move |_, _| {
        *count.lock().unwrap() += 1;
    })));
    f.ty.set_change_notifier(Some(f.notifier()));
    f.tell(EndpointEvent::Gone(id("mic")));
    assert_eq!(f.finish(), [DeviceChange::Removed(id("mic"))]);
    assert_eq!(*old.lock().unwrap(), 0);
    assert!(f.listener.lock().unwrap().is_none(), "still registered");

    // A new watcher starts from what is active then.
    f.unplugged.store(true, Ordering::Relaxed);
    f.ty.set_change_notifier(Some(f.notifier()));
    f.tell(EndpointEvent::Gone(id("mic")));
    f.tell(EndpointEvent::Appeared(id("mic")));
    f.tell(EndpointEvent::Active(id("mic")));
    assert_eq!(f.finish(), [DeviceChange::Added(id("mic"))]);
}

#[test]
fn b5_a_watcher_that_cannot_start_returns_the_error() {
    let backend = MockBackend {
        broken: Some(0x8889_0010),
        ..MockBackend::default()
    };
    let ty = DeviceType::new(backend, WasapiMode::Shared);
    let notifier = DeviceChangeNotifier::new(ManualLoop::new().task_sender(), |_, _| {});
    let e = ty.try_set_change_notifier(Some(notifier)).unwrap_err();
    assert_eq!(e.hresult(), Some(0x8889_0010_u32 as i32));
}

/// Sends the name of the thread that calls `stopped`.
struct TellsStopped(std::sync::mpsc::Sender<Option<String>>);

impl AudioCallback for TellsStopped {
    fn process(
        &mut self,
        _: AudioBlock<'_, f32>,
        _: AudioBlockMut<'_, f32>,
        _: &mut DeviceRtCtx<'_>,
    ) {
    }

    fn stopped(&mut self) {
        let _ = self
            .0
            .send(std::thread::current().name().map(str::to_owned));
    }
}

#[test]
fn b5_unplugging_a_running_device_stops_it_and_tells_the_callback() {
    let mut endpoint = MockEndpoint::new("speakers", Flow::Render);
    let event = |i: u64| Event {
        at: i * 100_000,
        played: 480,
        ..Event::default()
    };
    endpoint.script.events = (1..=3).map(event).collect();
    endpoint.script.then_fail = Some(0x8889_0004);
    let backend = MockBackend {
        endpoints: vec![endpoint.clone()],
        ..MockBackend::default()
    };
    let ty = DeviceType::new(backend, WasapiMode::Shared);
    let mut dev = ty.try_create(&id("speakers")).unwrap();
    let setup = AudioDeviceSetup::new(48e3, 480).with_outputs(ChannelMask::first(2));
    dev.open(&setup).unwrap();
    let (tell, told) = channel();
    dev.start(Box::new(TellsStopped(tell))).unwrap();

    // Nobody calls `stop`, and still the callback hears that it is over.
    let thread = told.recv_timeout(Duration::from_secs(20)).unwrap();
    assert_eq!(thread.as_deref(), Some("syrp-wasapi-stopped"));
    let deadline = Instant::now() + Duration::from_secs(20);
    while dev.is_running() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(endpoint.log.stops.load(Ordering::Relaxed), 1);

    let (unused, _) = channel();
    let again = dev.start(Box::new(TellsStopped(unused)));
    assert_eq!(again, Err(DeviceError::Disconnected));
    assert!(dev.stop().is_some(), "the callback comes back");
    assert!(told.try_recv().is_err(), "`stopped` is called once");
    assert!(dev.stop().is_none());
    assert_eq!(dev.open(&setup), Err(DeviceError::Disconnected));
}
