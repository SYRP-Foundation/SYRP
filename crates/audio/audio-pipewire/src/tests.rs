//! Behaviour tests against the mock daemon; they run on every OS.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_device_api::{
    AudioCallback, AudioDevice, AudioDeviceSetup, AudioDeviceType, ChannelMask, DeviceChange,
    DeviceChangeNotifier, DeviceError, DeviceId, DeviceRtCtx,
};
use syrp_error::Diagnostic;
use syrp_loop_api::{ManualLoop, MessageLoop};
use syrp_rt::{GuardedAllocator, no_alloc};

use crate::graph::Class;
use crate::mock::{MockDaemon, MockIo};
use crate::seam::{Clock, lock};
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

fn setup(inputs: ChannelMask, outputs: ChannelMask) -> AudioDeviceSetup {
    AudioDeviceSetup::new(48e3, 64)
        .with_inputs(inputs)
        .with_outputs(outputs)
}

/// Two outputs, no inputs.
fn stereo() -> AudioDeviceSetup {
    setup(ChannelMask::default(), ChannelMask::first(2))
}

/// Two monitors in, two outputs.
fn duplex() -> AudioDeviceSetup {
    setup(ChannelMask::first(2), ChannelMask::first(2))
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Counts its lifecycle calls and plays each input, scaled by 2, on the same output.
#[derive(Default)]
struct Probe {
    stopped: AtomicU32,
    /// `(position, frames)` of each block; capacity reserved so `process` never allocates.
    blocks: Mutex<Vec<(u64, usize)>>,
}

struct ProbeCallback(Arc<Probe>);

impl AudioCallback for ProbeCallback {
    fn about_to_start(&mut self, _: &AudioDeviceSetup) {
        lock(&self.0.blocks).reserve(64);
    }
    fn process(
        &mut self,
        input: AudioBlock<'_, f32>,
        mut output: AudioBlockMut<'_, f32>,
        rt: &mut DeviceRtCtx<'_>,
    ) {
        lock(&self.0.blocks).push((rt.sample_position(), output.frames()));
        for c in 0..output.channels().min(input.channels()) {
            for (o, i) in output.channel_mut(c).iter_mut().zip(input.channel(c)) {
                *o = i * 2.0;
            }
        }
    }
    fn stopped(&mut self) {
        self.0.stopped.fetch_add(1, Ordering::Relaxed);
    }
}

fn clock(rate: u32, frames: u32) -> Clock {
    Clock {
        rate,
        frames,
        ..Clock::default()
    }
}

/// Runs one guarded cycle of the open node, which has 2 inputs and 2 outputs.
fn cycle(daemon: &MockDaemon, clock: Clock, inputs: &[f32]) -> Vec<f32> {
    let (_, events) = daemon.node().expect("an open node");
    let frames = clock.frames as usize;
    let mut outputs = vec![9.0; frames * 2];
    let mut io = MockIo {
        frames,
        inputs,
        outputs: &mut outputs,
    };
    no_alloc(|| events.process(clock, &mut io));
    outputs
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

#[test]
fn b4_sinks_and_sources_are_devices_named_by_node_name() {
    let (daemon, ty) = backend();
    assert_eq!(ty.name(), "PipeWire");
    let list: Vec<_> = ty.devices().iter().map(|d| d.id().to_string()).collect();
    assert_eq!(list, ["speakers", "mic"]);
    assert_eq!(ty.default_device(), Some(id("speakers")));
    let dev = ty.create(&id("speakers")).unwrap();
    assert_eq!(dev.info().name(), "The speakers");
    assert_eq!(dev.output_channel_names(), ["1", "2"]);
    assert!(dev.input_channel_names().is_empty());
    let mic = ty.create(&id("mic")).unwrap();
    assert_eq!(mic.input_channel_names(), ["1"]);
    assert!(mic.output_channel_names().is_empty());
    assert_eq!(dev.available_sample_rates(), [44.1e3, 48e3]);
    assert_eq!(dev.available_buffer_sizes().first(), Some(&32));
    assert_eq!(dev.available_buffer_sizes().last(), Some(&2048));
    // The default follows the metadata.
    daemon.add_device("headset", Class::Sink, 2);
    daemon.set_default(Some("headset"));
    assert_eq!(ty.default_device(), Some(id("headset")));
    daemon.set_default(None);
    assert_eq!(ty.default_device(), None);
}

#[test]
fn b4_without_a_daemon_nothing_is_listed_and_create_says_why() {
    let (daemon, ty) = backend();
    daemon.edit(|s| s.down = Some(PipeWireError::Unavailable));
    assert!(ty.devices().is_empty());
    assert_eq!(ty.default_device(), None);
    let r = ty.create_pipewire(&id("speakers"));
    assert_eq!(r.err(), Some(PipeWireError::Unavailable));
    assert_eq!(ty.create(&id("mic")).err(), Some(DeviceError::NotFound));
    daemon.edit(|s| s.down = None);
    assert_eq!(ty.probe(), Ok(()));
    let unknown = [
        ty.create_pipewire(&id("nobody")),
        ty.create_duplex(&id("speakers"), &id("nobody")),
    ];
    for r in unknown {
        assert_eq!(r.err(), Some(DeviceError::NotFound.into()));
    }
}

#[test]
fn b4_open_requests_rate_and_quantum_and_links_one_port_per_channel() {
    let (daemon, ty) = backend();
    let mut dev = ty.create(&id("speakers")).unwrap();
    let second = ChannelMask::default().with(1);
    let request = AudioDeviceSetup::new(44.1e3, 256).with_outputs(second);
    dev.open(&request).unwrap();
    assert_eq!(dev.current_setup(), Some(request));
    let (spec, _) = daemon.node().unwrap();
    assert_eq!((spec.name.as_str(), spec.rate), ("App", 44_100));
    assert_eq!((spec.frames, spec.inputs.len()), (256, 0));
    let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
    assert_eq!(daemon.links(), [pair("out_2", "playback_2")]);
    dev.close();
    assert!(daemon.node().is_none() && daemon.links().is_empty());

    // Two devices in one node; a sink used as input gives its monitor.
    let mono = setup(ChannelMask::first(1), ChannelMask::first(1));
    for (input, port) in [("mic", "capture_1"), ("speakers", "monitor_1")] {
        let mut dev = ty.create_duplex(&id("speakers"), &id(input)).unwrap();
        dev.open_pipewire(&mono).unwrap();
        let expected = [pair(port, "in_1"), pair("out_1", "playback_1")];
        assert_eq!(daemon.links(), expected);
    }
}

#[test]
fn b4_open_reports_the_granted_quantum_and_refuses_another_rate() {
    let (daemon, ty) = backend();
    let mut dev = ty.create(&id("speakers")).unwrap();
    daemon.edit(|s| s.fixed = Some((48_000, 1024)));
    dev.open(&stereo()).unwrap();
    assert_eq!(dev.current_setup().unwrap().buffer_size(), 1024);
    daemon.edit(|s| s.fixed = Some((44_100, 64)));
    assert_eq!(dev.open(&stereo()), Err(DeviceError::UnsupportedSetup));
    assert_eq!(dev.current_setup(), None);
    assert!(daemon.node().is_none());
    daemon.edit(|s| s.fixed = None);
    let none = ChannelMask::default();
    let bad = [
        AudioDeviceSetup::new(96e3, 64),
        AudioDeviceSetup::new(48e3, 65),
        setup(none.with(0), none),
        setup(none, none.with(2)),
    ];
    for s in bad {
        assert_eq!(dev.open(&s), Err(DeviceError::UnsupportedSetup));
    }
}

#[test]
fn b4_failed_steps_close_the_device_with_their_coded_error() {
    let (daemon, ty) = backend();
    let mut dev = ty.create_pipewire(&id("speakers")).unwrap();
    daemon.edit(|s| s.refuse_nodes = true);
    let r = dev.open_pipewire(&stereo());
    assert_eq!(r, Err(PipeWireError::NodeRefused));
    daemon.edit(|s| (s.refuse_nodes, s.lose_links) = (false, true));
    let r = dev.open_pipewire(&stereo());
    assert_eq!(r, Err(PipeWireError::LinkFailed));
    assert!(dev.current_setup().is_none() && daemon.node().is_none());
}

#[test]
fn b4_process_converts_blocks_without_allocating() {
    let (daemon, ty) = backend();
    let mut dev = ty.create_duplex(&id("speakers"), &id("speakers")).unwrap();
    dev.open(&duplex()).unwrap();
    let input: Vec<f32> = (0..300).map(|i| i as f32).collect();
    let doubled: Vec<f32> = input.iter().map(|s| s * 2.0).collect();
    let run = |frames: u32| cycle(&daemon, clock(48_000, frames), &input);
    // Open but not started: silence.
    assert_eq!(run(64), [0.0; 128]);
    let probe = Arc::new(Probe::default());
    dev.start(Box::new(ProbeCallback(probe.clone()))).unwrap();
    assert!(dev.is_running());
    assert_eq!(run(64), doubled[..128]);
    // A quantum above the open size is split.
    assert_eq!(run(150), doubled);
    let blocks = [(0, 64), (64, 64), (128, 64), (192, 22)];
    assert_eq!(*lock(&probe.blocks), blocks);
    let again = dev.start(Box::new(ProbeCallback(probe.clone())));
    assert_eq!(again, Err(DeviceError::AlreadyRunning));
    assert!(dev.stop().is_some());
    assert!(dev.stop().is_none());
    assert_eq!(probe.stopped.load(Ordering::Relaxed), 1);
    assert_eq!(run(64), [0.0; 128]);
}

#[test]
fn b4_xruns_and_latency_come_from_the_drivers_clock() {
    let (daemon, ty) = backend();
    let mut dev = ty.create(&id("speakers")).unwrap();
    assert_eq!((dev.xrun_count(), dev.output_latency()), (Some(0), 0));
    dev.open(&stereo()).unwrap();
    for (delay, xrun) in [(0, 0), (-100, 500), (-100, 500), (-100, 900)] {
        let c = Clock {
            delay,
            xrun,
            ..clock(48_000, 64)
        };
        cycle(&daemon, c, &[]);
    }
    assert_eq!(dev.xrun_count(), Some(2));
    assert_eq!((dev.input_latency(), dev.output_latency()), (0, 164));
}

#[test]
fn b4_a_rate_change_node_error_or_removal_disconnects() {
    let causes: [fn(&MockDaemon); 4] = [
        |d| drop(cycle(d, clock(44_100, 64), &[])),
        |d| {
            let (_, events) = d.node().unwrap();
            no_alloc(|| events.failed());
        },
        |d| d.remove_device("speakers"),
        MockDaemon::shut_down,
    ];
    for (i, cause) in causes.iter().enumerate() {
        let (daemon, ty) = backend();
        let mut dev = ty.create(&id("speakers")).unwrap();
        dev.open(&stereo()).unwrap();
        let probe = Arc::new(Probe::default());
        dev.start(Box::new(ProbeCallback(probe.clone()))).unwrap();
        cause(&daemon);
        // The monitor thread calls `stopped`; nobody has to call `stop` first.
        let stopped = || probe.stopped.load(Ordering::Relaxed);
        wait_until("stopped", || stopped() == 1);
        assert!(!dev.is_running(), "cause {i}");
        assert_eq!(dev.current_setup(), None);
        let retry = dev.start(Box::new(ProbeCallback(probe.clone())));
        assert_eq!(retry, Err(DeviceError::Disconnected));
        assert!(dev.stop().is_some(), "the callback is still handed back");
        assert_eq!(stopped(), 1, "stopped runs once");
        let reopened = dev.open(&stereo());
        let expected = if i < 2 {
            Ok(())
        } else {
            Err(DeviceError::Disconnected)
        };
        assert_eq!(reopened, expected, "cause {i}");
    }
}

#[test]
fn b4_a_restarted_daemon_works_again_but_old_nodes_stay_lost() {
    let (daemon, ty) = backend();
    let mut dev = ty.create(&id("speakers")).unwrap();
    dev.open(&stereo()).unwrap();
    daemon.shut_down();
    daemon.edit(|s| s.down = None);
    // Whoever reconnects first, the old node is gone.
    assert_eq!(ty.devices().len(), 2);
    wait_until("the loss", || dev.current_setup().is_none());
    assert_eq!(dev.open(&stereo()), Ok(()));
    assert_eq!(dev.current_setup(), Some(stereo()));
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
    // Our own node is not a device change.
    let mut dev = ty.create(&id("speakers")).unwrap();
    dev.open(&stereo()).unwrap();
    dev.close();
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
