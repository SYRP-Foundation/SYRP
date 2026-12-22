//! Loopback through a real PipeWire daemon (B6).
//!
//! The daemon tests start a private `pipewire` with a null sink and skip when it is not
//! installed. The device-lab tests need the default sink's output 1 cabled to the default
//! source's input 1.
#![cfg(target_os = "linux")]

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_audio_pipewire::{PipeWireDevice, PipeWireDeviceType, PipeWireOptions};
use syrp_device_api::{
    AudioCallback, AudioDevice, AudioDeviceSetup, AudioDeviceType, ChannelMask, DeviceChange,
    DeviceChangeNotifier, DeviceError, DeviceId, DeviceRtCtx,
};
use syrp_loop_api::{ManualLoop, MessageLoop};
use syrp_rt::{GuardedAllocator, no_alloc};

#[global_allocator]
static ALLOC: GuardedAllocator = GuardedAllocator;

const RATE: u32 = 48_000;
const FRAMES: u32 = 256;
const SINK: &str = "syrp-null";

/// A daemon with nothing but a stereo null sink and its driver.
const CONFIG: &str = r#"
context.properties = {
    core.daemon = true
    core.name = pipewire-0
    support.dbus = false
    default.clock.rate = 48000
    default.clock.allowed-rates = [ 44100 48000 ]
    default.clock.quantum = 1024
    default.clock.min-quantum = 32
    default.clock.max-quantum = 2048
}
context.spa-libs = {
    audio.convert.* = audioconvert/libspa-audioconvert
    support.* = support/libspa-support
}
context.modules = [
    { name = libpipewire-module-protocol-native }
    { name = libpipewire-module-metadata }
    { name = libpipewire-module-spa-node-factory }
    { name = libpipewire-module-client-node }
    { name = libpipewire-module-access }
    { name = libpipewire-module-adapter }
    { name = libpipewire-module-link-factory }
]
context.objects = [
    { factory = spa-node-factory
        args = {
            factory.name = support.node.driver
            node.name = Dummy-Driver
            node.group = pipewire.dummy
            priority.driver = 20000
        }
    }
    { factory = adapter
        args = {
            factory.name = support.null-audio-sink
            node.name = "syrp-null"
            node.description = "Syrp Null"
            media.class = Audio/Sink
            audio.position = [ FL FR ]
            monitor.channel-volumes = false
            object.linger = true
            node.param.PortConfig = {
                direction = Input
                mode = dsp
                monitor = true
                format = {
                    mediaType = audio
                    mediaSubtype = raw
                    format = F32P
                    rate = 48000
                    channels = 2
                    position = [ FL FR ]
                }
            }
        }
    }
    { factory = metadata args = { metadata.name = default } }
]
"#;

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A private daemon with its socket and configuration in its own directory.
struct Daemon {
    directory: PathBuf,
    process: Child,
}

impl Daemon {
    /// `None` when `pipewire` is not installed.
    fn start(tag: &str) -> Option<Daemon> {
        let name = format!("syrp-pw-{tag}-{}", std::process::id());
        let directory = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("daemon.conf"), CONFIG).unwrap();
        let Some(process) = Self::spawn(&directory) else {
            std::fs::remove_dir_all(&directory).unwrap();
            return None;
        };
        let daemon = Daemon { directory, process };
        daemon.wait_for_sink();
        Some(daemon)
    }

    fn restart(&mut self) {
        self.process = Self::spawn(&self.directory).unwrap();
        self.wait_for_sink();
    }

    fn wait_for_sink(&self) {
        let ty = self.backend();
        wait_until("the null sink", || {
            let dev = ty.create(&DeviceId::new(SINK));
            dev.is_ok_and(|d| d.output_channel_names().len() == 2)
        });
    }

    fn spawn(directory: &PathBuf) -> Option<Child> {
        let spawned = Command::new("pipewire")
            .arg("-c")
            .arg(directory.join("daemon.conf"))
            .env("PIPEWIRE_RUNTIME_DIR", directory)
            .env("XDG_RUNTIME_DIR", directory)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match spawned {
            Ok(process) => Some(process),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("skipped: pipewire is not installed");
                None
            }
            Err(e) => panic!("pipewire could not be started: {e}"),
        }
    }

    fn backend(&self) -> PipeWireDeviceType {
        let socket = self.directory.join("pipewire-0");
        let options = PipeWireOptions::new().with_remote_name(socket.to_str().unwrap());
        PipeWireDeviceType::with_options(options)
    }

    fn kill(&mut self) {
        self.process.kill().unwrap();
        self.process.wait().unwrap();
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

/// Sample `n` of the test signal: distinct, exactly representable, never 0.
fn signal(n: usize) -> f32 {
    ((n * 7919) % 65_521 + 1) as f32 / 65_536.0
}

/// Plays `signal` on output 1 and records input 1 from the same frame on.
struct Recorder {
    recorded: Arc<Mutex<Vec<f32>>>,
    written: Arc<AtomicUsize>,
    stopped: Arc<AtomicU32>,
}

impl AudioCallback for Recorder {
    fn process(
        &mut self,
        input: AudioBlock<'_, f32>,
        mut output: AudioBlockMut<'_, f32>,
        rt: &mut DeviceRtCtx<'_>,
    ) {
        no_alloc(|| {
            let start = rt.sample_position() as usize;
            for (i, s) in output.channel_mut(0).iter_mut().enumerate() {
                *s = signal(start + i);
            }
            // Uncontended: the test reads only after `stop`.
            let mut recorded = self.recorded.lock().unwrap();
            for (i, s) in input.channel(0).iter().enumerate() {
                if let Some(slot) = recorded.get_mut(start + i) {
                    *slot = *s;
                }
            }
            self.written
                .store(start + input.frames(), Ordering::Release);
        });
    }
    fn stopped(&mut self) {
        self.stopped.fetch_add(1, Ordering::Release);
    }
}

fn recorder(frames: usize) -> Recorder {
    Recorder {
        recorded: Arc::new(Mutex::new(vec![0.0; frames])),
        written: Arc::default(),
        stopped: Arc::default(),
    }
}

/// The delay of `recorded` against `signal`, checking every sample after it. What comes before
/// is silence, or the last cycle of an earlier run.
fn delay_of(recorded: &[f32]) -> usize {
    let delay = recorded.iter().position(|s| *s == signal(0));
    let delay = delay.expect("the signal came back");
    for (n, s) in recorded[delay..].iter().enumerate() {
        assert_eq!(*s, signal(n), "frame {n} after a delay of {delay}");
    }
    delay
}

fn mono() -> AudioDeviceSetup {
    AudioDeviceSetup::new(f64::from(RATE), FRAMES)
        .with_inputs(ChannelMask::first(1))
        .with_outputs(ChannelMask::first(1))
}

/// The null sink with its own monitor as input.
fn looped(ty: &PipeWireDeviceType) -> PipeWireDevice {
    let sink = DeviceId::new(SINK);
    ty.create_duplex(&sink, &sink).unwrap()
}

#[test]
fn b6_a_signal_comes_back_exactly_through_a_private_daemon() {
    let Some(daemon) = Daemon::start("loop") else {
        return;
    };
    let ty = daemon.backend();
    let listed: Vec<_> = ty.devices();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name(), "Syrp Null");
    let mut dev = looped(&ty);
    assert_eq!(dev.input_channel_names(), ["FL", "FR"]);
    assert_eq!(dev.output_channel_names(), ["FL", "FR"]);
    assert_eq!(dev.available_sample_rates(), [44.1e3, 48e3]);
    dev.open_pipewire(&mono()).unwrap();
    assert_eq!(dev.current_setup(), Some(mono()));
    let frames = 100 * FRAMES as usize;
    for _ in 0..2 {
        let r = recorder(frames);
        let (recorded, written) = (r.recorded.clone(), r.written.clone());
        dev.start(Box::new(r)).unwrap();
        wait_until("the recording", || {
            written.load(Ordering::Acquire) >= frames
        });
        assert!(dev.stop().is_some());
        let delay = delay_of(&recorded.lock().unwrap());
        eprintln!("delay {delay}");
        assert_eq!(delay, FRAMES as usize);
    }
    // Another rate and size on the same daemon.
    let other = AudioDeviceSetup::new(44.1e3, 512).with_outputs(ChannelMask::first(2));
    dev.open_pipewire(&other).unwrap();
    assert_eq!(dev.current_setup(), Some(other));
}

#[test]
fn b6_killing_the_daemon_disconnects_and_is_reported() {
    let Some(mut daemon) = Daemon::start("kill") else {
        return;
    };
    let ty = daemon.backend();
    let lp = ManualLoop::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    ty.set_change_notifier(Some(DeviceChangeNotifier::new(
        lp.task_sender(),
        move |_, c| sink.lock().unwrap().push(c.clone()),
    )));
    let mut dev = looped(&ty);
    dev.open(&mono()).unwrap();
    let r = recorder(0);
    let (written, stopped) = (r.written.clone(), r.stopped.clone());
    dev.start(Box::new(r)).unwrap();
    wait_until("audio", || written.load(Ordering::Acquire) > 0);
    daemon.kill();
    wait_until("stopped", || stopped.load(Ordering::Acquire) == 1);
    assert!(!dev.is_running());
    assert_eq!(dev.open(&mono()), Err(DeviceError::Disconnected));
    let change = || {
        wait_until("a change", || {
            lp.run_until_idle().unwrap();
            !seen.lock().unwrap().is_empty()
        });
        std::mem::take(&mut *seen.lock().unwrap())
    };
    assert_eq!(change(), [DeviceChange::Removed(DeviceId::new(SINK))]);

    // The same device works again after a restart.
    daemon.restart();
    assert_eq!(change(), [DeviceChange::Added(DeviceId::new(SINK))]);
    wait_until("the device to open", || dev.open(&mono()).is_ok());
}

/// Plays one click a second on output 1 and notes when it comes back on input 1.
struct Click {
    rate: u64,
    /// Frames from the last click to the first loud input frame after it, plus one.
    delay: Arc<AtomicUsize>,
}

impl AudioCallback for Click {
    fn process(
        &mut self,
        input: AudioBlock<'_, f32>,
        mut output: AudioBlockMut<'_, f32>,
        rt: &mut DeviceRtCtx<'_>,
    ) {
        let start = rt.sample_position();
        for (i, s) in output.channel_mut(0).iter_mut().enumerate() {
            *s = if (start + i as u64).is_multiple_of(self.rate) {
                0.9
            } else {
                0.0
            };
        }
        let loud = input.channel(0).iter().position(|s| s.abs() > 0.2);
        if let Some(i) = loud.filter(|_| self.delay.load(Ordering::Relaxed) == 0) {
            let delay = (start + i as u64) % self.rate;
            self.delay.store(delay as usize + 1, Ordering::Release);
        }
    }
}

/// Opens the default sink with the first source, first channel each way.
fn lab_device(ty: &PipeWireDeviceType) -> (PipeWireDevice, AudioDeviceSetup) {
    let sink = ty.default_device().expect("a sink");
    let is_source = |id: &DeviceId| {
        let dev = ty.create(id).unwrap();
        dev.output_channel_names().is_empty() && !dev.input_channel_names().is_empty()
    };
    let mut ids = ty.devices().into_iter().map(|d| d.id().clone());
    let source = ids.find(is_source).expect("a source");
    let mut dev = ty.create_duplex(&sink, &source).unwrap();
    dev.open_pipewire(&mono()).unwrap();
    let setup = dev.current_setup().unwrap();
    (dev, setup)
}

#[test]
#[ignore = "device-lab"]
fn b6_lab_reported_latency_matches_a_cable_within_one_buffer() {
    let ty = PipeWireDeviceType::new();
    let (mut dev, setup) = lab_device(&ty);
    let delay = Arc::new(AtomicUsize::new(0));
    let click = Click {
        rate: setup.sample_rate() as u64,
        delay: delay.clone(),
    };
    dev.start(Box::new(click)).unwrap();
    wait_until("the click", || delay.load(Ordering::Acquire) > 0);
    let measured = delay.load(Ordering::Acquire) as i64 - 1;
    let reported = i64::from(dev.input_latency() + dev.output_latency());
    let off = (measured - reported).abs();
    assert!(
        off <= i64::from(setup.buffer_size()),
        "measured {measured}, reported {reported}"
    );
}

#[test]
#[ignore = "device-lab"]
fn b6_lab_a_daemon_restart_while_running_disconnects_and_recovers() {
    let ty = PipeWireDeviceType::new();
    let (mut dev, setup) = lab_device(&ty);
    let r = recorder(0);
    let stopped = r.stopped.clone();
    dev.start(Box::new(r)).unwrap();
    eprintln!("restart the PipeWire daemon now");
    wait_until("the daemon to stop", || {
        stopped.load(Ordering::Acquire) == 1
    });
    wait_until("the daemon to return", || dev.open(&setup).is_ok());
}
