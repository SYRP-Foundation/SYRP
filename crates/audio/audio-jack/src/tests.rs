//! Behaviour tests against the mock server; they run on every OS.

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

use crate::mock::{MockIo, MockServer};
use crate::server::lock;
use crate::{JackDeviceType, JackError, JackOptions, JackPort, PortDirection};

#[global_allocator]
static ALLOC: GuardedAllocator = GuardedAllocator;

const SYSTEM: &str = "jack:system";

fn backend(options: JackOptions) -> (MockServer, JackDeviceType) {
    let server = MockServer::new();
    let ty = JackDeviceType::with_server(Arc::new(server.clone()), options);
    (server, ty)
}

fn setup(inputs: ChannelMask, outputs: ChannelMask) -> AudioDeviceSetup {
    AudioDeviceSetup::new(48e3, 64)
        .with_inputs(inputs)
        .with_outputs(outputs)
}

fn stereo() -> AudioDeviceSetup {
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
    started: AtomicU32,
    stopped: AtomicU32,
    /// `(position, frames)` of each block; capacity reserved so `process` never allocates.
    blocks: Mutex<Vec<(u64, usize)>>,
}

struct ProbeCallback(Arc<Probe>);

impl AudioCallback for ProbeCallback {
    fn about_to_start(&mut self, _: &AudioDeviceSetup) {
        lock(&self.0.blocks).reserve(64);
        self.0.started.fetch_add(1, Ordering::Relaxed);
    }
    fn process(
        &mut self,
        input: AudioBlock<'_, f32>,
        mut output: AudioBlockMut<'_, f32>,
        rt: &mut DeviceRtCtx<'_>,
    ) {
        lock(&self.0.blocks).push((rt.sample_position(), output.frames()));
        for c in 0..output.channels().min(input.channels()) {
            assert!(output.channel(c).iter().all(|s| *s == 0.0));
            for (o, i) in output.channel_mut(c).iter_mut().zip(input.channel(c)) {
                *o = i * 2.0;
            }
        }
    }
    fn stopped(&mut self) {
        self.0.stopped.fetch_add(1, Ordering::Relaxed);
    }
}

/// Runs one guarded cycle of client `name` with 2 inputs and 2 outputs.
fn cycle(server: &MockServer, name: &str, frames: usize, inputs: &[f32]) -> Vec<f32> {
    let events = server.events(name).expect("an active client");
    let mut outputs = vec![9.0; frames * 2];
    let mut io = MockIo {
        frames,
        inputs,
        outputs: &mut outputs,
    };
    no_alloc(|| events.process(frames, &mut io));
    outputs
}

#[test]
fn b1_every_error_code_is_catalogued() {
    let text = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../errors/device.toml"
    ));
    let (source, destination) = (String::new(), String::new());
    let errors = [
        JackError::Unavailable,
        JackError::ServerNotRunning,
        JackError::ClientRefused { status: 1 },
        JackError::PortRegistration { port: "p".into() },
        JackError::Activation,
        JackError::Connection {
            source,
            destination,
        },
        JackError::OtherServerInUse,
    ];
    for (i, e) in errors.iter().enumerate() {
        assert_eq!(e.code().as_str(), format!("SYRP-DEVICE-{:04}", 500 + i));
        assert!(text.contains(&format!("code = \"{}\"", e.code())), "{e:?}");
        assert!(!e.to_string().is_empty());
    }
}

#[test]
fn b1_trait_methods_map_errors_to_the_nearest_contract_error() {
    let of = |e: JackError| DeviceError::from(e);
    assert_eq!(of(JackError::Unavailable), DeviceError::NotFound);
    assert_eq!(of(JackError::ServerNotRunning), DeviceError::Disconnected);
    assert_eq!(of(JackError::Activation), DeviceError::Disconnected);
    let wrapped = JackError::from(DeviceError::UnsupportedSetup);
    assert_eq!(wrapped.code().as_str(), "SYRP-DEVICE-0002");
    assert_eq!(of(wrapped), DeviceError::UnsupportedSetup);
}

#[test]
fn b2_clients_with_audio_ports_are_devices_syrp_choice() {
    let (server, ty) = backend(JackOptions::new());
    assert_eq!(ty.name(), "JACK");
    let list: Vec<_> = ty.devices().iter().map(|d| d.id().to_string()).collect();
    assert_eq!(list, [SYSTEM, "jack:synth"]);
    assert_eq!(ty.default_device(), Some(DeviceId::new(SYSTEM)));
    let mut dev = ty.create(&DeviceId::new(SYSTEM)).unwrap();
    assert_eq!(dev.info().name(), "system");
    assert_eq!(dev.input_channel_names(), ["capture_1", "capture_2"]);
    assert_eq!(dev.output_channel_names(), ["playback_1", "playback_2"]);
    // Our own clients are not devices, open or not.
    dev.open(&stereo()).unwrap();
    assert_eq!(server.client_names(), ["Syrp control", "Syrp"]);
    assert_eq!(ty.devices().len(), 2);
}

#[test]
fn b2_without_jack_nothing_is_listed_and_create_says_why() {
    let (server, ty) = backend(JackOptions::new());
    server.edit(|s| s.down = Some(JackError::Unavailable));
    let id = DeviceId::new(SYSTEM);
    assert!(ty.devices().is_empty());
    assert_eq!(ty.default_device(), None);
    assert_eq!(ty.create_jack(&id).err(), Some(JackError::Unavailable));
    assert_eq!(ty.create(&id).err(), Some(DeviceError::NotFound));
    server.edit(|s| s.down = Some(JackError::ServerNotRunning));
    assert_eq!(ty.probe(), Err(JackError::ServerNotRunning));
    // The backend recovers by itself when a server appears.
    server.edit(|s| s.down = None);
    assert_eq!(ty.probe(), Ok(()));
    for unknown in ["jack:nobody", "system", "jack:Syrp control"] {
        let r = ty.create_jack(&DeviceId::new(unknown));
        assert_eq!(r.err(), Some(DeviceError::NotFound.into()));
    }
}

#[test]
fn b2_rate_and_buffer_size_are_the_servers() {
    let (_server, ty) = backend(JackOptions::new());
    let mut dev = ty.create(&DeviceId::new(SYSTEM)).unwrap();
    assert_eq!(dev.available_sample_rates(), [48e3]);
    assert_eq!(dev.available_buffer_sizes(), [64]);
    let none = ChannelMask::default();
    let bad = [
        AudioDeviceSetup::new(44_100.0, 64),
        AudioDeviceSetup::new(48e3, 128),
        setup(none.with(2), none),
        setup(none, none.with(2)),
    ];
    for s in bad {
        dev.open(&stereo()).unwrap();
        assert_eq!(dev.open(&s), Err(DeviceError::UnsupportedSetup));
        assert_eq!(dev.current_setup(), None);
    }
}

#[test]
fn b2_open_registers_one_port_per_active_channel_and_connects_them_syrp_choice() {
    let (server, ty) = backend(JackOptions::new().with_client_name("App"));
    let mut dev = ty.create_jack(&DeviceId::new(SYSTEM)).unwrap();
    let second = ChannelMask::default().with(1);
    dev.open_jack(&setup(second, ChannelMask::first(2)))
        .unwrap();
    assert_eq!(dev.client_name(), Some("App"));
    let own = |s: &mut crate::mock::State| -> Vec<String> {
        let mine = s.ports.iter().filter(|p| p.name().starts_with("App:"));
        mine.map(|p| p.name().to_owned()).collect()
    };
    assert_eq!(server.edit(own), ["App:in_2", "App:out_1", "App:out_2"]);
    let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
    let expected = [
        pair("system:capture_2", "App:in_2"),
        pair("App:out_1", "system:playback_1"),
        pair("App:out_2", "system:playback_2"),
    ];
    assert_eq!(server.edit(|s| s.connections.clone()), expected);
    dev.close();
    assert!(server.edit(own).is_empty());

    let (server, ty) = backend(JackOptions::new().with_auto_connect(false));
    let mut dev = ty.create(&DeviceId::new(SYSTEM)).unwrap();
    dev.open(&stereo()).unwrap();
    assert!(server.edit(|s| s.connections.is_empty()));
}

#[test]
fn b2_a_failed_connection_closes_the_device_with_its_coded_error() {
    let (server, ty) = backend(JackOptions::new());
    server.edit(|s| s.refuse = Some("system:playback_2".into()));
    let mut dev = ty.create_jack(&DeviceId::new(SYSTEM)).unwrap();
    let e = dev.open_jack(&stereo()).unwrap_err();
    assert_eq!(e.code().as_str(), "SYRP-DEVICE-0505");
    assert_eq!(dev.current_setup(), None);
    assert_eq!(server.client_names(), ["Syrp control"]);
}

#[test]
fn b2_process_converts_blocks_without_allocating() {
    let (server, ty) = backend(JackOptions::new());
    let mut dev = ty.create(&DeviceId::new(SYSTEM)).unwrap();
    dev.open(&stereo()).unwrap();
    let input: Vec<f32> = (0..128).map(|i| i as f32).collect();
    // Open but not started: silence.
    assert_eq!(cycle(&server, "Syrp", 64, &input), [0.0; 128]);
    let probe = Arc::new(Probe::default());
    dev.start(Box::new(ProbeCallback(probe.clone()))).unwrap();
    assert!(dev.is_running());
    let doubled: Vec<f32> = input.iter().map(|s| s * 2.0).collect();
    assert_eq!(cycle(&server, "Syrp", 64, &input), doubled);
    assert_eq!(cycle(&server, "Syrp", 64, &input), doubled);
    assert_eq!(*lock(&probe.blocks), [(0, 64), (64, 64)]);
    let again = dev.start(Box::new(ProbeCallback(probe.clone())));
    assert_eq!(again, Err(DeviceError::AlreadyRunning));
    assert!(dev.stop().is_some());
    assert!(dev.stop().is_none());
    assert_eq!(probe.stopped.load(Ordering::Relaxed), 1);
    assert_eq!(cycle(&server, "Syrp", 64, &input), [0.0; 128]);
}

#[test]
fn b2_a_larger_server_buffer_is_split_into_blocks_of_the_open_size() {
    let (server, ty) = backend(JackOptions::new());
    let mut dev = ty.create(&DeviceId::new(SYSTEM)).unwrap();
    dev.open(&stereo()).unwrap();
    let probe = Arc::new(Probe::default());
    dev.start(Box::new(ProbeCallback(probe.clone()))).unwrap();
    let input: Vec<f32> = (0..300).map(|i| i as f32).collect();
    let doubled: Vec<f32> = input.iter().map(|s| s * 2.0).collect();
    assert_eq!(cycle(&server, "Syrp", 150, &input), doubled);
    assert_eq!(*lock(&probe.blocks), [(0, 64), (64, 64), (128, 22)]);
}

#[test]
fn b2_xruns_are_counted_from_open() {
    let (server, ty) = backend(JackOptions::new());
    let mut dev = ty.create(&DeviceId::new(SYSTEM)).unwrap();
    assert_eq!(dev.xrun_count(), Some(0));
    dev.open(&stereo()).unwrap();
    let events = server.events("Syrp").unwrap();
    no_alloc(|| {
        events.xrun();
        events.xrun();
    });
    assert_eq!(dev.xrun_count(), Some(2));
    dev.open(&stereo()).unwrap();
    assert_eq!(dev.xrun_count(), Some(0));
}

#[test]
fn b2_latency_is_the_port_range_plus_one_buffer() {
    let (server, ty) = backend(JackOptions::new());
    server.edit(|s| s.latency = (100, 200));
    let mut dev = ty.create(&DeviceId::new(SYSTEM)).unwrap();
    assert_eq!((dev.input_latency(), dev.output_latency()), (0, 0));
    dev.open(&stereo()).unwrap();
    assert_eq!((dev.input_latency(), dev.output_latency()), (164, 264));
    let outputs = setup(ChannelMask::default(), ChannelMask::first(1));
    dev.open(&outputs).unwrap();
    assert_eq!((dev.input_latency(), dev.output_latency()), (0, 264));
}

#[test]
fn b2_server_shutdown_stops_the_callback_and_disconnects() {
    let (server, ty) = backend(JackOptions::new());
    let mut dev = ty.create_jack(&DeviceId::new(SYSTEM)).unwrap();
    dev.open(&stereo()).unwrap();
    let probe = Arc::new(Probe::default());
    dev.start(Box::new(ProbeCallback(probe.clone()))).unwrap();
    server.shut_down();
    // The monitor thread calls `stopped`; nobody has to call `stop` first.
    let stopped = || probe.stopped.load(Ordering::Relaxed);
    wait_until("stopped", || stopped() == 1);
    assert!(!dev.is_running());
    assert_eq!((dev.current_setup(), dev.client_name()), (None, None));
    let retry = dev.start(Box::new(ProbeCallback(probe.clone())));
    assert_eq!(retry, Err(DeviceError::Disconnected));
    assert_eq!(probe.started.load(Ordering::Relaxed), 1);
    assert!(dev.stop().is_some(), "the callback is still handed back");
    assert_eq!(stopped(), 1, "stopped runs once");
    assert_eq!(dev.open(&stereo()), Err(DeviceError::Disconnected));
    server.edit(|s| s.down = None);
    assert_eq!(dev.open(&stereo()), Ok(()));
}

#[test]
fn b2_stop_waits_for_the_running_cycle_and_never_blocks_audio() {
    let (server, ty) = backend(JackOptions::new());
    let mut dev = ty.create(&DeviceId::new(SYSTEM)).unwrap();
    dev.open(&stereo()).unwrap();
    let events = server.events("Syrp").unwrap();
    let quit = Arc::new(AtomicU32::new(0));
    let flag = quit.clone();
    let audio = std::thread::spawn(move || {
        let (inputs, mut outputs) = ([1.0; 128], [0.0; 128]);
        while flag.load(Ordering::Relaxed) == 0 {
            let mut io = MockIo {
                frames: 64,
                inputs: &inputs,
                outputs: &mut outputs,
            };
            no_alloc(|| events.process(64, &mut io));
            // Either the callback ran for the whole cycle or the output is silent.
            assert!(outputs == [2.0; 128] || outputs == [0.0; 128]);
        }
    });
    for _ in 0..200 {
        let inside = Arc::new(AtomicU32::new(0));
        let seen = inside.clone();
        let cb = move |i: AudioBlock<'_, f32>,
                       mut o: AudioBlockMut<'_, f32>,
                       _: &mut DeviceRtCtx<'_>| {
            seen.store(1, Ordering::SeqCst);
            for c in 0..2 {
                for (o, i) in o.channel_mut(c).iter_mut().zip(i.channel(c)) {
                    *o = i * 2.0;
                }
            }
            seen.store(0, Ordering::SeqCst);
        };
        dev.start(Box::new(cb)).unwrap();
        std::thread::yield_now();
        assert!(dev.stop().is_some());
        assert_eq!(inside.load(Ordering::SeqCst), 0, "no cycle outlives stop");
    }
    quit.store(1, Ordering::Relaxed);
    audio.join().unwrap();
}

/// The changes a notifier delivered on the message thread so far.
fn delivered(lp: &ManualLoop, seen: &Mutex<Vec<DeviceChange>>) -> Vec<DeviceChange> {
    lp.run_until_idle().unwrap();
    std::mem::take(&mut lock(seen))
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
        got.extend(delivered(lp, seen));
        got.len() >= expected.len()
    });
    assert_eq!(got, expected);
}

#[test]
fn b3_client_and_port_events_reach_the_notifier_through_the_loop() {
    let (server, ty) = backend(JackOptions::new());
    let (lp, id) = (ManualLoop::new(), |n: &str| DeviceId::new(n));
    let (n, seen) = notifier(&lp);
    ty.set_change_notifier(Some(n));
    let sampler = JackPort::new("sampler:out".into(), PortDirection::Output, false);
    server.change_ports(|p| p.push(sampler.clone()));
    wait_for_changes(&lp, &seen, &[DeviceChange::Added(id("jack:sampler"))]);
    // A second port of a known device and our own ports are not device changes.
    let second = JackPort::new("sampler:in".into(), PortDirection::Input, false);
    server.change_ports(|p| p.push(second));
    let mut dev = ty.create(&id(SYSTEM)).unwrap();
    dev.open(&stereo()).unwrap();
    server.change_ports(|p| p.retain(|p| !p.name().starts_with("system:")));
    let expected = [
        DeviceChange::Removed(id(SYSTEM)),
        DeviceChange::DefaultChanged,
    ];
    wait_for_changes(&lp, &seen, &expected);
    ty.set_change_notifier(None);
    server.change_ports(Vec::clear);
    std::thread::sleep(Duration::from_millis(30));
    assert!(delivered(&lp, &seen).is_empty());
}

#[test]
fn b3_a_server_stopping_and_starting_is_reported() {
    let (server, ty) = backend(JackOptions::new());
    let lp = ManualLoop::new();
    let (n, seen) = notifier(&lp);
    ty.set_change_notifier(Some(n));
    server.shut_down();
    let ids = [DeviceId::new(SYSTEM), DeviceId::new("jack:synth")];
    let [a, b] = ids.clone().map(DeviceChange::Removed);
    wait_for_changes(&lp, &seen, &[a, b, DeviceChange::DefaultChanged]);
    server.edit(|s| s.down = None);
    let [a, b] = ids.map(DeviceChange::Added);
    wait_for_changes(&lp, &seen, &[a, b, DeviceChange::DefaultChanged]);
}

#[test]
fn b3_a_device_whose_client_quits_is_disconnected() {
    let (server, ty) = backend(JackOptions::new());
    let mut dev = ty.create(&DeviceId::new("jack:synth")).unwrap();
    let mono = setup(ChannelMask::first(1), ChannelMask::default());
    dev.open(&mono).unwrap();
    let probe = Arc::new(Probe::default());
    dev.start(Box::new(ProbeCallback(probe.clone()))).unwrap();
    server.change_ports(|p| p.retain(|p| !p.name().starts_with("synth:")));
    wait_until("stopped", || probe.stopped.load(Ordering::Relaxed) == 1);
    assert_eq!(dev.current_setup(), None);
    assert_eq!(dev.open(&mono), Err(DeviceError::Disconnected));
}

#[test]
fn b3_ports_are_listed_connected_and_disconnected_by_name() {
    let (server, ty) = backend(JackOptions::new());
    let ports = ty.ports().unwrap();
    assert_eq!(ports.len(), 5);
    let p = &ports[3];
    let facts = (p.name(), p.direction(), p.is_physical());
    assert_eq!(facts, ("system:playback_1", PortDirection::Input, true));
    let (from, to) = ("synth:out", "system:playback_1");
    ty.connect(from, to).unwrap();
    let pair = (from.to_owned(), to.to_owned());
    assert_eq!(server.edit(|s| s.connections.clone()), [pair]);
    ty.disconnect(from, to).unwrap();
    assert!(server.edit(|s| s.connections.is_empty()));
    for r in [ty.disconnect(from, to), ty.connect(to, from)] {
        assert_eq!(r.unwrap_err().code().as_str(), "SYRP-DEVICE-0505");
    }
}

/// The real library: whatever this machine has, probing and listing agree and do not crash.
#[test]
fn b2_the_real_backend_lists_nothing_without_a_server() {
    let ty = JackDeviceType::with_options(JackOptions::new().with_server_name("syrp-no-server"));
    let e = ty.probe().unwrap_err();
    assert!(
        matches!(e, JackError::Unavailable | JackError::ServerNotRunning),
        "{e:?}"
    );
    assert!(ty.devices().is_empty());
}
