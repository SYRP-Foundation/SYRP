// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3: the device's states, its threads, and how a callback starts and ends.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_audio_basics::convert::SampleFormat;
use syrp_device_api::{AudioCallback, AudioDeviceSetup, ChannelMask, DeviceError, DeviceId};
use syrp_device_api::{DeviceInfo, DeviceRtCtx};

use super::mock::{Mock, Op, Sim, only};
use crate::AlsaError;
use crate::device::Device;
use crate::pcm::{Errno, PcmSource};

const LONG: Duration = Duration::from_secs(10);

#[derive(Debug, PartialEq)]
enum Event {
    About(AudioDeviceSetup, ThreadId),
    Block(ThreadId),
    Stopped(ThreadId),
}

/// Reports its calls; `process` reports only the first and then slows the loop down.
struct Probe {
    events: Sender<Event>,
    blocks: u32,
    panics: bool,
}

impl AudioCallback for Probe {
    fn about_to_start(&mut self, setup: &AudioDeviceSetup) {
        let _ = self
            .events
            .send(Event::About(*setup, thread::current().id()));
    }

    fn process(
        &mut self,
        _: AudioBlock<'_, f32>,
        _: AudioBlockMut<'_, f32>,
        _: &mut DeviceRtCtx<'_>,
    ) {
        assert!(!self.panics, "a callback that panics");
        if self.blocks == 0 {
            let _ = self.events.send(Event::Block(thread::current().id()));
        }
        self.blocks += 1;
        thread::sleep(Duration::from_millis(1));
    }

    fn stopped(&mut self) {
        let _ = self.events.send(Event::Stopped(thread::current().id()));
    }
}

fn probe(panics: bool) -> (Box<Probe>, Receiver<Event>) {
    let (events, seen) = channel();
    let blocks = 0;
    (
        Box::new(Probe {
            events,
            blocks,
            panics,
        }),
        seen,
    )
}

fn device(mock: &Mock) -> Device<Mock> {
    let source = Some(PcmSource::Name("mock".into()));
    let info = DeviceInfo::new(DeviceId::new("mock"), "Mock");
    Device::new(Arc::new(mock.clone()), info, source.clone(), source, true)
}

fn playing(script: &[(Op, u32, Errno)]) -> Mock {
    let mut out = only(SampleFormat::Int16);
    out.script = script.iter().copied().collect();
    Mock::new(None, Some(out))
}

fn setup() -> AudioDeviceSetup {
    AudioDeviceSetup::new(48_000.0, 64).with_outputs(ChannelMask::first(2))
}

fn wait_until(mut done: impl FnMut() -> bool) {
    let end = Instant::now() + LONG;
    while !done() {
        assert!(Instant::now() < end, "timed out");
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn b3_start_and_stop_call_back_in_order_and_off_the_audio_thread() {
    let mock = playing(&[]);
    let mut dev = device(&mock);
    dev.open(&setup()).unwrap();
    assert_eq!((dev.setup(), dev.latency()), (Some(setup()), (0, 192)));
    for _ in 0..2 {
        let (callback, seen) = probe(false);
        dev.start(callback).unwrap();
        assert!(dev.is_running());
        let me = thread::current().id();
        assert_eq!(seen.recv_timeout(LONG), Ok(Event::About(setup(), me)));
        let Ok(Event::Block(audio)) = seen.recv_timeout(LONG) else {
            panic!("no block")
        };
        assert_ne!(audio, me);
        let (second, _keep) = probe(false);
        assert_eq!(dev.start(second), Err(DeviceError::AlreadyRunning.into()));
        assert!(dev.stop().is_some() && dev.stop().is_none());
        let Ok(Event::Stopped(on)) = seen.recv_timeout(LONG) else {
            panic!("no stop")
        };
        assert_ne!(on, audio);
        assert!(seen.try_recv().is_err(), "stopped is called once");
        assert!(!dev.is_running());
    }
    dev.close();
    assert_eq!((dev.setup(), dev.latency()), (None, (0, 0)));
    assert!(!mock.world().playback.as_ref().unwrap().open);
    assert_eq!(dev.start(probe(false).0), Err(DeviceError::NotOpen.into()));
}

#[test]
fn b3_a_vanished_device_stops_its_callback_and_reports_disconnected() {
    let mock = playing(&[(Op::Avail, 12, Errno::NODEV)]);
    let mut dev = device(&mock);
    dev.open(&setup()).unwrap();
    let (callback, seen) = probe(false);
    dev.start(callback).unwrap();
    // `stopped` arrives without anyone calling `stop`, and not on the audio thread.
    let events: Vec<Event> = (0..3).map(|_| seen.recv_timeout(LONG).unwrap()).collect();
    let [Event::About(..), Event::Block(audio), Event::Stopped(on)] = &events[..] else {
        panic!("{events:?}")
    };
    assert_ne!(audio, on);
    wait_until(|| !dev.is_running());
    let gone = AlsaError::Gone { errno: -19 };
    assert_eq!(dev.last_error(), Some(gone));
    assert!(dev.stop().is_some(), "the callback comes back");
    assert!(seen.try_recv().is_err(), "but is not stopped twice");
    assert_eq!(dev.start(probe(false).0), Err(gone));
    assert_eq!(DeviceError::from(gone), DeviceError::Disconnected);
    // Plugged in again.
    dev.open(&setup()).unwrap();
    dev.start(probe(false).0).unwrap();
}

#[test]
fn b3_a_stream_that_cannot_start_returns_the_error() {
    let mock = playing(&[(Op::Start, 0, Errno(-5))]);
    let mut dev = device(&mock);
    dev.open(&setup()).unwrap();
    let (callback, seen) = probe(false);
    assert_eq!(
        dev.start(callback),
        Err(AlsaError::StreamFailed { errno: -5 })
    );
    let calls: Vec<Event> = seen.try_iter().collect();
    assert!(matches!(calls[..], [Event::About(..), Event::Stopped(_)]));
    dev.start(probe(false).0).unwrap();
}

#[test]
fn b3_a_panicking_callback_closes_the_device() {
    let mut dev = device(&playing(&[]));
    dev.open(&setup()).unwrap();
    dev.start(probe(true).0).unwrap();
    wait_until(|| !dev.is_running());
    assert!(dev.stop().is_none());
    assert_eq!(
        (dev.setup(), dev.last_error()),
        (None, Some(AlsaError::ThreadFailed))
    );
    dev.open(&setup()).unwrap();
}

#[test]
fn b3_open_refuses_what_the_device_lacks() {
    let mock = Mock::new(Some(Sim::default()), Some(Sim::default()));
    let mut dev = device(&mock);
    let base = setup();
    let refused = [
        AudioDeviceSetup::new(48_000.5, 64),
        AudioDeviceSetup::new(f64::NAN, 64),
        AudioDeviceSetup::new(-1.0, 64),
        AudioDeviceSetup::new(48_000.0, 0),
        AudioDeviceSetup::new(1_000.0, 64),
        AudioDeviceSetup::new(48_000.0, 100_000),
        base.with_outputs(ChannelMask::first(3)),
        base.with_inputs(ChannelMask::default().with(2)),
    ];
    for setup in refused {
        dev.open(&base).unwrap();
        let result = dev.open(&setup);
        assert_eq!(
            result,
            Err(AlsaError::Unsupported { errno: -22 }),
            "{setup:?}"
        );
        assert_eq!((dev.setup(), dev.last_error()), (None, result.err()));
        assert!(!mock.world().playback.as_ref().unwrap().open);
    }
    // No active channel still clocks the callback.
    dev.open(&AudioDeviceSetup::new(48_000.0, 64)).unwrap();
    let (callback, seen) = probe(false);
    dev.start(callback).unwrap();
    assert!(matches!(seen.iter().nth(1), Some(Event::Block(_))));
}

#[test]
fn b3_opening_a_busy_device_works_once_it_is_free() {
    let mock = playing(&[]);
    mock.world().open_error = Some(Errno::BUSY);
    let mut dev = device(&mock);
    assert_eq!(dev.open(&setup()), Err(AlsaError::Busy { errno: -16 }));
    mock.world().open_error = None;
    dev.open(&setup()).unwrap();
    assert_eq!(dev.last_error(), None);
    assert_eq!(dev.output_channel_names().len(), 2);
}

#[test]
fn b3_xruns_are_counted_since_open() {
    let mock = playing(&[(Op::Avail, 12, Errno::PIPE)]);
    let mut dev = device(&mock);
    dev.open(&setup()).unwrap();
    dev.start(probe(false).0).unwrap();
    wait_until(|| dev.xruns() == 1);
    drop(dev.stop());
    assert_eq!(dev.xruns(), 1);
    dev.open(&setup()).unwrap();
    assert_eq!(dev.xruns(), 0);
}
