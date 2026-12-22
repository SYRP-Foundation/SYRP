//! Loopback through a real JACK server (B6).
//!
//! The server tests start a private `jackd` with the dummy driver and skip when it is not
//! installed. The device-lab tests need a sound card with output 1 cabled to input 1.
#![cfg(target_os = "linux")]

use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_audio_jack::{JackDeviceType, JackOptions};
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

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A private `jackd` with the dummy driver.
struct Server {
    name: String,
    process: Child,
    /// libjack handles one server per process, so the tests take turns.
    _turn: MutexGuard<'static, ()>,
}

static TURN: Mutex<()> = Mutex::new(());

impl Server {
    /// `None` when `jackd` is not installed.
    fn start(tag: &str) -> Option<Server> {
        let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        let name = format!("syrp-{tag}-{}", std::process::id());
        let server = Server {
            process: Self::spawn(&name)?,
            name,
            _turn: turn,
        };
        server.wait_for_answer();
        Some(server)
    }

    /// Runs `jackd` again under the same name.
    fn restart(&mut self) {
        self.process = Self::spawn(&self.name).unwrap();
        self.wait_for_answer();
    }

    fn wait_for_answer(&self) {
        let probe = self.backend();
        wait_until("the server to answer", || probe.probe().is_ok());
    }

    fn spawn(name: &str) -> Option<Child> {
        let spawned = Command::new("jackd")
            .args(["--no-realtime", "--name", name, "-d", "dummy"])
            .args(["-r", &RATE.to_string(), "-p", &FRAMES.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match spawned {
            Ok(process) => Some(process),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("skipped: jackd is not installed");
                None
            }
            Err(e) => panic!("jackd could not be started: {e}"),
        }
    }

    fn backend(&self) -> JackDeviceType {
        let options = JackOptions::new()
            .with_server_name(&self.name)
            .with_auto_connect(false);
        JackDeviceType::with_options(options)
    }

    fn kill(&mut self) {
        self.process.kill().unwrap();
        self.process.wait().unwrap();
    }
}

impl Drop for Server {
    /// Asks `jackd` to quit, because a killed one leaves its shared memory and one of JACK's
    /// few server slots behind.
    fn drop(&mut self) {
        let pid = self.process.id().to_string();
        let asked = Command::new("kill").arg(pid).status();
        if !asked.is_ok_and(|s| s.success()) {
            let _ = self.process.kill();
        }
        let _ = self.process.wait();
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

#[test]
fn b6_a_signal_comes_back_exactly_through_a_private_server() {
    let Some(server) = Server::start("loop") else {
        return;
    };
    let jack = server.backend();
    let system = DeviceId::new("jack:system");
    assert_eq!(jack.default_device(), Some(system.clone()));
    let mut dev = jack.create_jack(&system).unwrap();
    assert_eq!(dev.available_sample_rates(), [f64::from(RATE)]);
    assert_eq!(dev.available_buffer_sizes(), [FRAMES]);
    dev.open_jack(&mono()).unwrap();
    let name = dev.client_name().unwrap().to_owned();
    let (from, to) = (format!("{name}:out_1"), format!("{name}:in_1"));
    jack.connect(&from, &to).unwrap();
    jack.connect(&from, &to).unwrap();
    let frames = 100 * FRAMES as usize;
    let mut delays = Vec::new();
    for _ in 0..2 {
        let r = recorder(frames);
        let (recorded, written) = (r.recorded.clone(), r.written.clone());
        dev.start(Box::new(r)).unwrap();
        wait_until("the recording", || {
            written.load(Ordering::Acquire) >= frames
        });
        assert!(dev.stop().is_some());
        delays.push(delay_of(&recorded.lock().unwrap()));
    }
    // A client that feeds itself gets its own output one cycle later.
    assert_eq!(delays, [FRAMES as usize; 2]);
    jack.disconnect(&from, &to).unwrap();
    assert!(jack.disconnect(&from, &to).is_err());
}

#[test]
fn b6_killing_the_server_disconnects_and_is_reported() {
    let Some(mut server) = Server::start("kill") else {
        return;
    };
    let jack = server.backend();
    let lp = ManualLoop::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    jack.set_change_notifier(Some(DeviceChangeNotifier::new(
        lp.task_sender(),
        move |_, c| sink.lock().unwrap().push(c.clone()),
    )));
    let system = DeviceId::new("jack:system");
    let mut dev = jack.create(&system).unwrap();
    dev.open(&mono()).unwrap();
    let r = recorder(0);
    let (written, stopped) = (r.written.clone(), r.stopped.clone());
    dev.start(Box::new(r)).unwrap();
    wait_until("audio", || written.load(Ordering::Acquire) > 0);
    server.kill();
    wait_until("stopped", || stopped.load(Ordering::Acquire) == 1);
    assert!(!dev.is_running());
    assert_eq!(dev.open(&mono()), Err(DeviceError::Disconnected));
    let changes = |n: usize| {
        wait_until("changes", || {
            lp.run_until_idle().unwrap();
            seen.lock().unwrap().len() >= n
        });
        std::mem::take(&mut *seen.lock().unwrap())
    };
    let gone = DeviceChange::Removed(system.clone());
    assert_eq!(changes(2), [gone, DeviceChange::DefaultChanged]);

    // The same device works again after a restart.
    server.restart();
    let back = DeviceChange::Added(system);
    assert_eq!(changes(2), [back, DeviceChange::DefaultChanged]);
    assert_eq!(dev.open(&mono()), Ok(()));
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

/// Opens the default server's sound card, first channel each way.
fn lab_device(jack: &JackDeviceType) -> (Box<dyn AudioDevice>, AudioDeviceSetup) {
    let id = jack.default_device().expect("a running JACK server");
    let mut dev = jack.create(&id).unwrap();
    let (rate, size) = (
        dev.available_sample_rates()[0],
        dev.available_buffer_sizes()[0],
    );
    let setup = AudioDeviceSetup::new(rate, size)
        .with_inputs(ChannelMask::first(1))
        .with_outputs(ChannelMask::first(1));
    dev.open(&setup).unwrap();
    (dev, setup)
}

#[test]
#[ignore = "device-lab"]
fn b6_lab_reported_latency_matches_a_cable_within_one_buffer() {
    let jack = JackDeviceType::new();
    let (mut dev, setup) = lab_device(&jack);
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
fn b6_lab_a_server_restart_while_running_disconnects_and_recovers() {
    let jack = JackDeviceType::new();
    let (mut dev, setup) = lab_device(&jack);
    let r = recorder(0);
    let stopped = r.stopped.clone();
    dev.start(Box::new(r)).unwrap();
    eprintln!("restart the JACK server now");
    wait_until("the server to stop", || {
        stopped.load(Ordering::Acquire) == 1
    });
    wait_until("the server to return", || dev.open(&setup).is_ok());
}
