//! B4: devices that come, go and change under a running backend.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use syrp_device_api::{
    AudioDevice, AudioDeviceType, DeviceChange, DeviceChangeNotifier, DeviceError, DeviceId,
};
use syrp_loop_api::{ManualLoop, MessageLoop};

use crate::CoreAudioDeviceType;
use crate::hal::{Event, SYSTEM_OBJECT};
use crate::mock::{Cycle, MockDevice, MockHal};
use crate::tests::run::{probe, seen};
use crate::tests::{device, setup};

/// A backend whose notifier records what reaches the message loop.
struct Watched {
    hal: Arc<MockHal>,
    ty: CoreAudioDeviceType,
    lp: ManualLoop,
    got: Arc<Mutex<Vec<DeviceChange>>>,
}

impl Watched {
    fn new(hal: Arc<MockHal>) -> Self {
        let ty = CoreAudioDeviceType::with_hal(hal.clone());
        let (lp, got) = (ManualLoop::new(), Arc::<Mutex<Vec<_>>>::default());
        let log = Arc::clone(&got);
        let notifier = DeviceChangeNotifier::new(lp.task_sender(), move |_, c| {
            log.lock().unwrap().push(c.clone());
        });
        ty.set_change_notifier(Some(notifier));
        Watched { hal, ty, lp, got }
    }

    fn changes(&self) -> Vec<DeviceChange> {
        self.lp.run_until_idle().unwrap();
        std::mem::take(&mut *self.got.lock().unwrap())
    }
}

fn output(uid: &str) -> MockDevice {
    MockDevice::new(uid, &[], &[2])
}

fn id(uid: &str) -> DeviceId {
    DeviceId::new(uid)
}

#[test]
fn b4_added_removed_and_default_changes_are_reported() {
    let hal = MockHal::new();
    let a = hal.plug(output("a"));
    let w = Watched::new(hal);
    assert_eq!(w.changes(), [], "devices present before are not news");
    let b = w.hal.plug(output("b"));
    assert_eq!(w.changes(), [DeviceChange::Added(id("b"))]);
    w.hal.set_default(Some(b));
    assert_eq!(w.changes(), [DeviceChange::DefaultChanged]);
    w.hal.unplug(a);
    assert_eq!(w.changes(), [DeviceChange::Removed(id("a"))]);
}

#[test]
fn b4_only_real_changes_are_reported() {
    let w = Watched::new(MockHal::new());
    w.hal.plug(MockDevice::new("control-only", &[], &[]));
    let a = w.hal.plug(output("a"));
    w.hal.set_default(Some(a));
    w.changes();
    w.hal.set_default(Some(a));
    w.hal.notify(SYSTEM_OBJECT, Event::DeviceList);
    assert_eq!(w.changes(), []);
}

#[test]
fn b4_an_unreadable_list_is_retried_at_the_next_change() {
    let w = Watched::new(MockHal::new());
    w.hal.fail_list(-50);
    w.hal.plug(output("a"));
    assert_eq!(w.changes(), []);
    w.hal.fail_list(None);
    w.hal.plug(output("b"));
    let want = [DeviceChange::Added(id("a")), DeviceChange::Added(id("b"))];
    assert_eq!(w.changes(), want);
}

#[test]
fn b4_removing_the_notifier_or_the_backend_stops_the_reports() {
    let w = Watched::new(MockHal::new());
    assert_eq!(w.hal.listeners(), 2);
    w.ty.set_change_notifier(None);
    assert_eq!(w.hal.listeners(), 0);
    w.hal.plug(output("a"));
    assert_eq!(w.changes(), []);
    let Watched { hal, ty, .. } = Watched::new(w.hal);
    drop(ty);
    assert_eq!(hal.listeners(), 0);
}

#[test]
fn b4_a_refused_notifier_is_an_error_inherently() {
    let hal = MockHal::new();
    hal.fail_list(-50);
    let ty = CoreAudioDeviceType::with_hal(hal.clone());
    let notifier = DeviceChangeNotifier::new(ManualLoop::new().task_sender(), |_, _| {});
    let e = ty.try_set_change_notifier(Some(notifier)).unwrap_err();
    assert_eq!((e.os_status(), hal.listeners()), (Some(-50), 0));
}

#[test]
fn b4_unplugging_a_running_device_stops_it_and_its_callback() {
    let (hal, object, mut dev) = device(|_| {});
    dev.open(&setup(48e3, 64)).unwrap();
    let (cb, rx) = probe();
    dev.start(cb).unwrap();
    let gate = hal.running(object).remove(0);
    Cycle::new(&[2], &[2], 64).run(&gate, None);
    hal.unplug(object);
    assert!(!dev.is_running());
    // `stopped` arrives without any further call on the device.
    let wait = Duration::from_secs(60);
    assert_eq!(rx.recv_timeout(wait), Ok("about_to_start"));
    assert_eq!(rx.recv_timeout(wait), Ok("stopped"));
    assert_eq!(dev.start(probe().0), Err(DeviceError::Disconnected));
    assert!(dev.stop().is_some(), "the callback is still handed back");
    assert!(dev.stop().is_none() && hal.running(object).is_empty());
    assert_eq!(dev.open(&setup(48e3, 64)), Err(DeviceError::Disconnected));
    hal.plug(MockDevice::new("io", &[2], &[2]));
    dev.open(&setup(48e3, 64)).unwrap();
    dev.start(probe().0).unwrap();
}

#[test]
fn b4_a_rate_change_by_another_app_stops_the_device_syrp_choice() {
    let (hal, object, mut dev) = device(|_| {});
    dev.open(&setup(48e3, 64)).unwrap();
    let (cb, rx) = probe();
    dev.start(cb).unwrap();
    hal.change(object, Event::NominalRate, |d| d.rate = 44_100.0);
    assert!(!dev.is_running());
    assert!(dev.stop().is_some());
    assert_eq!(seen(&rx), ["about_to_start", "stopped"]);
    assert_eq!(dev.start(probe().0), Err(DeviceError::Disconnected));
    dev.open(&setup(48e3, 64)).unwrap();
    dev.start(probe().0).unwrap();
    assert!(dev.is_running());
}

#[test]
fn b4_notifications_that_change_nothing_leave_the_device_running() {
    let (hal, object, mut dev) = device(|_| {});
    dev.open(&setup(48e3, 64)).unwrap();
    dev.start(probe().0).unwrap();
    hal.notify(object, Event::NominalRate);
    hal.notify(object, Event::Alive);
    assert!(dev.is_running());
}

#[test]
fn b4_a_device_lost_while_idle_does_not_start() {
    let (hal, object, mut dev) = device(|_| {});
    dev.open(&setup(48e3, 64)).unwrap();
    hal.change(object, Event::NominalRate, |d| d.rate = 44_100.0);
    let (cb, rx) = probe();
    assert_eq!(dev.start(cb), Err(DeviceError::Disconnected));
    assert!(seen(&rx).is_empty() && dev.stop().is_none());
}

#[test]
fn b4_closing_a_lost_device_waits_for_its_callback() {
    let (hal, object, mut dev) = device(|_| {});
    dev.open(&setup(48e3, 64)).unwrap();
    let (cb, rx) = probe();
    dev.start(cb).unwrap();
    hal.unplug(object);
    drop(dev);
    assert_eq!(seen(&rx), ["about_to_start", "stopped"]);
    assert_eq!(hal.listeners(), 0);
}
