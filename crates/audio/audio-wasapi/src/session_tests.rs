// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Tests of opening, starting and stopping devices over the mock endpoint, named after the
//! behaviours of WP-2.2-08.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_device_api::{
    AudioCallback, AudioDevice, AudioDeviceSetup, ChannelMask, DeviceError, DeviceId, DeviceRtCtx,
};

use crate::device::{Device, DeviceType};
use crate::endpoint::{Flow, Sharing};
use crate::format::Encoding;
use crate::mock::{Event, Log, MockBackend, MockEndpoint, MockPacket, Script};
use crate::{WasapiErrorKind, WasapiMode};

const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Debug, PartialEq)]
enum Heard {
    AboutToStart(AudioDeviceSetup),
    Block {
        inputs: usize,
        outputs: usize,
        frames: usize,
    },
    Stopped,
}

/// Reports each call and the name of the thread it came on.
struct Reporter {
    to: Sender<(Heard, Option<String>)>,
    panics: bool,
}

impl Reporter {
    fn tell(&self, heard: Heard) {
        let thread = std::thread::current().name().map(str::to_owned);
        let _ = self.to.send((heard, thread));
    }
}

impl AudioCallback for Reporter {
    fn about_to_start(&mut self, setup: &AudioDeviceSetup) {
        self.tell(Heard::AboutToStart(*setup));
    }

    fn process(
        &mut self,
        input: AudioBlock<'_, f32>,
        output: AudioBlockMut<'_, f32>,
        _rt: &mut DeviceRtCtx<'_>,
    ) {
        self.tell(Heard::Block {
            inputs: input.channels(),
            outputs: output.channels(),
            frames: output.frames(),
        });
        assert!(!self.panics, "scripted panic");
    }

    fn stopped(&mut self) {
        self.tell(Heard::Stopped);
    }
}

type News = Receiver<(Heard, Option<String>)>;

fn reporter() -> (Box<Reporter>, News) {
    let (to, news) = channel();
    (Box::new(Reporter { to, panics: false }), news)
}

fn device(mode: WasapiMode, endpoint: &MockEndpoint) -> Device<MockBackend> {
    let backend = MockBackend {
        endpoints: vec![endpoint.clone()],
        ..MockBackend::default()
    };
    let ty = DeviceType::new(backend, mode);
    ty.try_create(&DeviceId::new(endpoint.id)).unwrap()
}

/// A render endpoint with `count` well-timed events.
fn speakers(count: u64) -> MockEndpoint {
    let mut endpoint = MockEndpoint::new("speakers", Flow::Render);
    endpoint.script.events = (1..=count)
        .map(|i| Event {
            at: i * 100_000,
            played: 480,
            ..Event::default()
        })
        .collect();
    endpoint
}

fn stereo_out(rate: f64, frames: u32) -> AudioDeviceSetup {
    AudioDeviceSetup::new(rate, frames).with_outputs(ChannelMask::first(2))
}

fn wait_for(what: &str, done: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + PATIENCE;
    while !done() {
        assert!(std::time::Instant::now() < deadline, "no {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn wait_for_events(log: &Log, count: u32) {
    wait_for("events", || log.events.load(Ordering::Relaxed) >= count);
}

#[test]
fn b3_a_shared_render_device_opens_runs_and_hands_the_callback_back() {
    let endpoint = speakers(3);
    let mut dev = device(WasapiMode::Shared, &endpoint);
    let setup = stereo_out(48e3, 480);
    dev.open(&setup).unwrap();
    assert_eq!(dev.current_setup(), Some(setup));
    // The stream latency of 5 ms is 240 frames, plus one period.
    assert_eq!((dev.input_latency(), dev.output_latency()), (0, 720));
    assert!(!dev.is_running());

    let (callback, news) = reporter();
    dev.start(callback).unwrap();
    assert!(dev.is_running());
    wait_for_events(&endpoint.log, 3);
    let returned = dev.stop().expect("the callback comes back");
    assert!(!dev.is_running());
    assert_eq!(dev.xrun_count(), Some(0));
    drop(returned);

    let news: Vec<_> = news.iter().collect();
    let here = std::thread::current().name().map(str::to_owned);
    assert_eq!(news[0], (Heard::AboutToStart(setup), here.clone()));
    assert_eq!(news.last(), Some(&(Heard::Stopped, here)));
    let blocks = &news[1..news.len() - 1];
    assert_eq!(
        blocks.len(),
        4,
        "one block before the start and one per event"
    );
    let audio = Some("syrp-wasapi-audio".to_owned());
    let block = Heard::Block {
        inputs: 0,
        outputs: 2,
        frames: 480,
    };
    assert!(blocks.iter().all(|b| b.0 == block && b.1 == audio));

    dev.close();
    assert_eq!((dev.current_setup(), dev.output_latency()), (None, 0));
}

#[test]
fn b3_a_capture_device_delivers_its_input() {
    let mut endpoint = MockEndpoint::new("mic", Flow::Capture);
    let samples = [0.5f32; 960].iter().flat_map(|x| x.to_le_bytes());
    endpoint.script.events = vec![Event {
        packets: vec![MockPacket {
            wire: samples.collect(),
            ..MockPacket::default()
        }],
        ..Event::default()
    }];
    let mut dev = device(WasapiMode::Shared, &endpoint);
    let setup = AudioDeviceSetup::new(48e3, 480).with_inputs(ChannelMask::default().with(1));
    dev.open(&setup).unwrap();
    assert_eq!((dev.input_latency(), dev.output_latency()), (720, 0));
    let heard = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&heard);
    let callback =
        move |i: AudioBlock<'_, f32>, _: AudioBlockMut<'_, f32>, _: &mut DeviceRtCtx<'_>| {
            sink.lock().unwrap().extend_from_slice(i.channel(0));
        };
    dev.start(Box::new(callback)).unwrap();
    wait_for("input", || heard.lock().unwrap().len() == 480);
    assert!(dev.stop().is_some());
    assert_eq!(*heard.lock().unwrap(), [0.5; 480]);
}

#[test]
fn b3_each_mode_opens_the_stream_its_documentation_asks_for() {
    let opened = |mode, setup: AudioDeviceSetup| {
        let mut endpoint = speakers(0);
        endpoint.exclusive = Ok(vec![(Encoding::I16, 48_000), (Encoding::I24, 48_000)]);
        let mut dev = device(mode, &endpoint);
        dev.open(&setup).unwrap();
        let (format, sharing) = endpoint.log.opened.lock().unwrap()[0];
        (
            format.encoding,
            format.rate,
            sharing,
            dev.current_setup().unwrap(),
        )
    };
    let setup = stereo_out(48e3, 480);
    let engine = |buffer| Sharing::Engine { buffer };
    let shared = opened(WasapiMode::Shared, setup);
    assert_eq!(shared, (Encoding::F32, 48_000, engine(960), setup));
    // The engine converts: 10 ms at 44.1 kHz are 441 frames, plus one block.
    let converted = stereo_out(44_100.0, 480);
    let expected = (Encoding::F32, 44_100, engine(921), converted);
    assert_eq!(opened(WasapiMode::Shared, converted), expected);

    let low = stereo_out(48e3, 144);
    let period = Sharing::LowLatency { period: 144 };
    let expected = (Encoding::F32, 48_000, period, low);
    assert_eq!(opened(WasapiMode::SharedLowLatency, low), expected);
    // IAudioClient3 cannot convert, so another rate gets the ordinary engine.
    let converted = stereo_out(44_100.0, 144);
    let expected = (Encoding::F32, 44_100, engine(585), converted);
    assert_eq!(opened(WasapiMode::SharedLowLatency, converted), expected);

    // Packed 24-bit is preferred to 16-bit, and the driver aligns 144 frames up to 160.
    let expected = (
        Encoding::I24,
        48_000,
        Sharing::Exclusive { period: 144 },
        stereo_out(48e3, 160),
    );
    assert_eq!(opened(WasapiMode::Exclusive, low), expected);
}

#[test]
fn b3_calls_out_of_order_follow_the_contract() {
    let endpoint = speakers(1);
    let mut dev = device(WasapiMode::Shared, &endpoint);
    assert_eq!(dev.start(reporter().0), Err(DeviceError::NotOpen));
    assert!(dev.stop().is_none());
    dev.open(&stereo_out(48e3, 480)).unwrap();
    dev.start(reporter().0).unwrap();
    assert_eq!(dev.start(reporter().0), Err(DeviceError::AlreadyRunning));
    assert!(dev.is_running());
    assert!(dev.stop().is_some());
    assert!(dev.stop().is_none());
    dev.start(reporter().0).unwrap();
    // Reopening stops the callback, and so does dropping the device.
    dev.open(&stereo_out(48e3, 144)).unwrap();
    assert!(!dev.is_running());
    let (callback, news) = reporter();
    dev.start(callback).unwrap();
    drop(dev);
    assert_eq!(news.iter().last().unwrap().0, Heard::Stopped);
    let count = |n: &std::sync::atomic::AtomicU32| n.load(Ordering::Relaxed);
    assert_eq!(
        (count(&endpoint.log.starts), count(&endpoint.log.stops)),
        (3, 3)
    );
}

#[test]
fn b3_an_endpoint_closed_to_exclusive_mode_says_why_at_open() {
    for (hresult, kind) in [
        (0x8889_000A, WasapiErrorKind::DeviceInUse),
        (0x8889_000E, WasapiErrorKind::ExclusiveModeNotAllowed),
    ] {
        let mut endpoint = speakers(0);
        endpoint.exclusive = Err(hresult);
        let mut dev = device(WasapiMode::Exclusive, &endpoint);
        let e = dev.try_open(&stereo_out(48e3, 480)).unwrap_err();
        assert_eq!((e.kind(), e.hresult()), (kind, Some(hresult as i32)));
    }
}

#[test]
fn b3_a_stream_that_cannot_start_returns_the_error() {
    let mut endpoint = speakers(0);
    endpoint.script = Script {
        events: Vec::new(),
        then_fail: Some(0x8889_0004),
        ..Script::default()
    };
    let mut dev = device(WasapiMode::Shared, &endpoint);
    dev.open(&stereo_out(48e3, 480)).unwrap();
    let (callback, news) = reporter();
    assert_eq!(dev.start(callback), Err(DeviceError::Disconnected));
    assert!(!dev.is_running());
    let news: Vec<_> = news.iter().map(|n| n.0).collect();
    assert!(matches!(news[..], [Heard::AboutToStart(_), Heard::Stopped]));
}

#[test]
fn b3_a_panicking_callback_ends_the_stream_only() {
    let mut dev = device(WasapiMode::Shared, &speakers(1));
    dev.open(&stereo_out(48e3, 480)).unwrap();
    let (mut callback, _news) = reporter();
    callback.panics = true;
    assert_eq!(dev.start(callback), Err(DeviceError::Disconnected));
    assert!(!dev.is_running());
    assert!(dev.stop().is_none());
    assert_eq!(
        dev.open(&stereo_out(48e3, 480)),
        Err(DeviceError::Disconnected)
    );
}

#[test]
fn b3_an_endpoint_unplugged_before_open_is_disconnected() {
    let unplugged = Arc::new(AtomicBool::new(false));
    let backend = MockBackend {
        endpoints: vec![speakers(0)],
        unplugged: Arc::clone(&unplugged),
        ..MockBackend::default()
    };
    let ty = DeviceType::new(backend, WasapiMode::Shared);
    let mut dev = ty.try_create(&DeviceId::new("speakers")).unwrap();
    unplugged.store(true, Ordering::Relaxed);
    let e = dev.try_open(&stereo_out(48e3, 480)).unwrap_err();
    assert_eq!(e.kind(), WasapiErrorKind::Invalidated);
    assert_eq!(dev.current_setup(), None);
}
