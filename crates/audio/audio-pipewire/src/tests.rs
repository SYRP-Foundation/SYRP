//! Behaviour tests; they run on every OS.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_device_api::{
    AudioDeviceSetup, AudioDeviceType, ChannelMask, DeviceChange, DeviceChangeNotifier,
    DeviceError, DeviceId, DeviceRtCtx,
};
use syrp_error::Diagnostic;
use syrp_loop_api::{ManualLoop, MessageLoop};
use syrp_rt::{GuardedAllocator, no_alloc};

use crate::engine::Engine;
use crate::graph::Class;
use crate::mock::MockDaemon;
use crate::seam::{Clock, PortIo, lock};
use crate::{PipeWireDeviceType, PipeWireError, PipeWireOptions};

#[global_allocator]
static ALLOC: GuardedAllocator = GuardedAllocator;

fn id(name: &str) -> DeviceId {
    DeviceId::new(name)
}

fn backend() -> (MockDaemon, PipeWireDeviceType) {
    let daemon = MockDaemon::new();
    let options = PipeWireOptions::new().with_node_name("App");
    let ty = PipeWireDeviceType::with_core(Arc::new(daemon.clone()), options);
    (daemon, ty)
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn b1_every_error_code_is_catalogued() {
    let text = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../errors/device.toml"
    ));
    let errors = [
        PipeWireError::Unavailable,
        PipeWireError::DaemonNotRunning,
        PipeWireError::Timeout { step: "x" },
        PipeWireError::NodeRefused,
        PipeWireError::LinkFailed,
    ];
    for (i, e) in errors.iter().enumerate() {
        assert_eq!(e.code().as_str(), format!("SYRP-DEVICE-{:04}", 550 + i));
        assert!(text.contains(&format!("code = \"{}\"", e.code())), "{e:?}");
        assert!(!e.to_string().is_empty());
    }
    let wrapped = PipeWireError::from(DeviceError::UnsupportedSetup);
    assert_eq!(wrapped.code().as_str(), "SYRP-DEVICE-0002");
    assert_eq!(DeviceError::from(wrapped), DeviceError::UnsupportedSetup);
}

/// One input and one output port.
struct Io([f32; 150], [f32; 150]);

impl PortIo for Io {
    fn read(&self, _: usize, offset: usize, dst: &mut [f32]) {
        dst.copy_from_slice(&self.0[offset..offset + dst.len()]);
    }
    fn write(&mut self, _: usize, offset: usize, src: &[f32]) {
        self.1[offset..offset + src.len()].copy_from_slice(src);
    }
    fn silence(&mut self) {
        self.1.fill(0.0);
    }
}

#[test]
fn b4_the_engine_splits_long_cycles_and_refuses_another_rate_without_allocating() {
    let blocks = Arc::new(Mutex::new(Vec::with_capacity(8)));
    let seen = blocks.clone();
    let callback =
        move |i: AudioBlock<'_, f32>, mut o: AudioBlockMut<'_, f32>, rt: &mut DeviceRtCtx<'_>| {
            lock(&seen).push((rt.sample_position(), i.frames()));
            o.channel_mut(0).copy_from_slice(i.channel(0));
        };
    let setup = AudioDeviceSetup::new(48e3, 64)
        .with_inputs(ChannelMask::first(1))
        .with_outputs(ChannelMask::first(1));
    let clock = |rate| Clock {
        rate,
        frames: 150,
        ..Clock::default()
    };
    let engine = Engine::new();
    let mut io = Io(std::array::from_fn(|i| i as f32 + 1.0), [9.0; 150]);
    assert!(no_alloc(|| engine.process(clock(48_000), &mut io)));
    assert_eq!(io.1, [0.0; 150], "silence without a callback");
    engine.start(Box::new(callback), &setup).unwrap();
    assert!(no_alloc(|| engine.process(clock(48_000), &mut io)));
    assert_eq!(io.1, io.0);
    assert!(!no_alloc(|| engine.process(clock(44_100), &mut io)));
    assert_eq!(io.1, [0.0; 150]);
    assert_eq!(*lock(&blocks), [(0, 64), (64, 64), (128, 22)]);
    assert_eq!(engine.granted(), Some((44_100, 150, 3)));
    assert!(engine.take().is_some() && !engine.is_running());
}

#[test]
fn b4_sinks_and_sources_are_devices_named_by_node_name() {
    let (daemon, ty) = backend();
    assert_eq!(ty.name(), "PipeWire");
    let list: Vec<_> = ty.devices().iter().map(|d| d.id().to_string()).collect();
    assert_eq!(list, ["speakers", "mic"]);
    assert_eq!(ty.default_device(), Some(id("speakers")));
    // The default follows the metadata.
    daemon.add_device("headset", Class::Sink, 2);
    daemon.set_default(Some("headset"));
    assert_eq!(ty.default_device(), Some(id("headset")));
    daemon.set_default(None);
    assert_eq!(ty.default_device(), None);
}

#[test]
fn b4_without_a_daemon_nothing_is_listed_and_probe_says_why() {
    let (daemon, ty) = backend();
    daemon.edit(|s| s.down = Some(PipeWireError::Unavailable));
    assert!(ty.devices().is_empty());
    assert_eq!(ty.default_device(), None);
    assert_eq!(ty.probe(), Err(PipeWireError::Unavailable));
    daemon.edit(|s| s.down = None);
    assert_eq!(ty.probe(), Ok(()));
    assert_eq!(ty.devices().len(), 2);
}

fn notifier(lp: &ManualLoop) -> (DeviceChangeNotifier, Arc<Mutex<Vec<DeviceChange>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    let n = DeviceChangeNotifier::new(lp.task_sender(), move |_, c| lock(&sink).push(c.clone()));
    (n, seen)
}

fn wait_for_changes(lp: &ManualLoop, seen: &Mutex<Vec<DeviceChange>>, expected: &[DeviceChange]) {
    let mut got = Vec::new();
    wait_until("device changes", || {
        assert!(lock(seen).is_empty(), "a change was delivered inline");
        lp.run_until_idle().unwrap();
        got.append(&mut lock(seen));
        got.len() >= expected.len()
    });
    assert_eq!(got, expected);
}

#[test]
fn b5_registry_and_metadata_events_reach_the_notifier_through_the_loop() {
    use DeviceChange::{Added, DefaultChanged, Removed};
    let (daemon, ty) = backend();
    let lp = ManualLoop::new();
    let (n, seen) = notifier(&lp);
    ty.set_change_notifier(Some(n));
    daemon.add_device("headset", Class::Sink, 2);
    wait_for_changes(&lp, &seen, &[Added(id("headset"))]);
    daemon.set_default(Some("headset"));
    wait_for_changes(&lp, &seen, &[DefaultChanged]);
    daemon.remove_device("headset");
    let gone = [Removed(id("headset")), DefaultChanged];
    wait_for_changes(&lp, &seen, &gone);
    ty.set_change_notifier(None);
    daemon.remove_device("mic");
    std::thread::sleep(Duration::from_millis(30));
    lp.run_until_idle().unwrap();
    assert!(lock(&seen).is_empty());
}

#[test]
fn b5_a_daemon_stopping_and_starting_is_reported() {
    let (daemon, ty) = backend();
    let lp = ManualLoop::new();
    let (n, seen) = notifier(&lp);
    ty.set_change_notifier(Some(n));
    daemon.shut_down();
    let ids = [id("speakers"), id("mic")];
    let [a, b] = ids.clone().map(DeviceChange::Removed);
    wait_for_changes(&lp, &seen, &[a, b, DeviceChange::DefaultChanged]);
    daemon.edit(|s| s.down = None);
    let [a, b] = ids.map(DeviceChange::Added);
    wait_for_changes(&lp, &seen, &[a, b, DeviceChange::DefaultChanged]);
}

/// The real library: whatever this machine has, probing and listing agree and do not crash.
#[test]
fn b4_the_real_backend_lists_nothing_without_a_daemon() {
    let options = PipeWireOptions::new().with_remote_name("syrp-no-daemon");
    let ty = PipeWireDeviceType::with_options(options);
    let e = ty.probe().unwrap_err();
    let expected = [PipeWireError::Unavailable, PipeWireError::DaemonNotRunning];
    assert!(expected.contains(&e), "{e:?}");
    assert!(ty.devices().is_empty());
}
