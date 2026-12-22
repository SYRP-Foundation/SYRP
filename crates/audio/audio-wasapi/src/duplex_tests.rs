// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Duplex tests over two scripted streams, named after the behaviours of WP-2.2-08.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_device_api::{
    AudioDevice, AudioDeviceSetup, ChannelMask, DeviceError, DeviceId, DeviceRtCtx,
};

use crate::WasapiMode;
use crate::device::DeviceType;
use crate::endpoint::Flow;
use crate::engine::{Engine, EngineConfig, Input};
use crate::fifo::MIN_SPACING;
use crate::format::{Encoding, WireFormat};
use crate::mock::{Event, Log, MockBackend, MockEndpoint, MockPacket, MockStream, Script};

const RATE: u32 = 48_000;
const SECOND: u64 = 10_000_000;

fn format(channels: u16) -> WireFormat {
    WireFormat {
        encoding: Encoding::I32,
        channels,
        rate: RATE,
        speakers: 0,
    }
}

/// Capture frame `i` as a sample: exact in an `f32`, and never 0.
fn sample(i: u64) -> i32 {
    ((i % (1 << 20)) as i32 + 1) << 8
}

/// Capture packets of `period` frames from a clock that runs `ppm` fast.
fn arrivals(seconds: u64, period: u64, ppm: i64) -> Vec<(u64, MockPacket)> {
    let real_rate = u64::from(RATE) * (1_000_000 + ppm) as u64;
    let count = seconds * u64::from(RATE) / period;
    let packet = |n: u64| {
        let frames = (n * period..(n + 1) * period).flat_map(|i| sample(i).to_le_bytes());
        let packet = MockPacket {
            wire: frames.collect(),
            position: n * period,
            ..MockPacket::default()
        };
        let end = (n + 1) * period;
        (
            (u128::from(end) * u128::from(SECOND) * 1_000_000 / u128::from(real_rate)) as u64,
            packet,
        )
    };
    (0..count).map(packet).collect()
}

struct Run {
    heard: Vec<f32>,
    xruns: u64,
}

fn run(seconds: u64, block: u32, period: u32, arrivals: Vec<(u64, MockPacket)>) -> Run {
    let events = seconds * u64::from(RATE) / u64::from(period);
    let event = |i: u64| Event {
        at: (i + 1) * u64::from(period) * SECOND / u64::from(RATE),
        played: period,
        ..Event::default()
    };
    let render = Script {
        events: (0..events).map(event).collect(),
        ..Script::default()
    };
    let capture = Script {
        arrivals,
        ..Script::default()
    };
    let log = Arc::new(Log::default());
    let config = EngineConfig {
        flow: Flow::Render,
        format: format(2),
        active: ChannelMask::first(2),
        block,
        period,
        exclusive: false,
    };
    let xruns = Arc::new(AtomicU64::new(0));
    let speakers = MockStream::new(format(2), period + block, render, Arc::clone(&log));
    let microphone = MockStream::new(format(1), 1_024, capture, log);
    let input = Input::new(microphone, format(1), ChannelMask::first(1), 480, &config).unwrap();
    let engine = Engine::new(speakers, config, Arc::clone(&xruns)).unwrap();
    let mut engine = engine.with_input(input);
    let room = Vec::with_capacity(((seconds + 1) * u64::from(RATE)) as usize);
    let heard = Arc::new(Mutex::new(room));
    let sink = Arc::clone(&heard);
    let mut callback =
        move |i: AudioBlock<'_, f32>, o: AudioBlockMut<'_, f32>, _: &mut DeviceRtCtx<'_>| {
            assert_eq!((i.channels(), o.channels(), i.frames()), (1, 2, o.frames()));
            sink.lock().unwrap().extend_from_slice(i.channel(0));
        };
    syrp_rt::no_alloc(|| {
        engine.start(&mut callback).unwrap();
        for _ in 0..events {
            engine.pass(&mut callback).unwrap();
        }
    });
    engine.stop().unwrap();
    Run {
        heard: std::mem::take(&mut *heard.lock().unwrap()),
        xruns: xruns.load(Ordering::Relaxed),
    }
}

/// The corrections in `heard`: where each happened, and by how many frames the input jumped
/// (1 dropped, -1 repeated).
fn corrections(heard: &[f32]) -> Vec<(usize, i64)> {
    let frame = |x: &f32| (f64::from(*x) * f64::from(1u32 << 23)) as i64;
    let first = heard.iter().position(|&x| x != 0.0).expect("some input");
    let pairs = heard[first..].windows(2).enumerate();
    pairs
        .map(|(i, w)| (first + i, (frame(&w[1]) - frame(&w[0])).rem_euclid(1 << 20)))
        .map(|(i, step)| (i, if step == 0 { -1 } else { step - 1 }))
        .filter(|&(_, jump)| jump != 0)
        .collect()
}

#[test]
fn b4_equal_clocks_pass_the_input_through_untouched() {
    for (block, period) in [(480, 480), (144, 480), (480, 441), (128, 128)] {
        let done = run(20, block, period, arrivals(20, 480, 0));
        assert_eq!(done.xruns, 0, "{block}/{period}");
        let found = corrections(&done.heard);
        assert!(found.is_empty(), "{block}/{period}: {}", found.len());
    }
}

#[test]
fn b4_clock_drift_drops_or_repeats_single_frames_at_a_bounded_rate_syrp_choice() {
    assert_eq!(MIN_SPACING, 512);
    for (block, period) in [(480, 480), (144, 480), (128, 128)] {
        for (ppm, jump) in [(1_000, 1), (-1_000, -1)] {
            let done = run(60, block, period, arrivals(61, 480, ppm));
            assert_eq!(done.xruns, 0, "{ppm} ppm, {block}/{period}");
            let found = corrections(&done.heard);
            assert!(
                found.iter().all(|c| c.1 == jump),
                "single frames, one way: {ppm} ppm"
            );
            let spacing = found.windows(2).map(|w| w[1].0 - w[0].0).min().unwrap();
            // Two corrections may sit at opposite ends of their blocks.
            assert!(
                spacing + block as usize >= MIN_SPACING as usize,
                "{spacing}"
            );
            // 1,000 ppm of 60 s are 2,880 frames. All but the slack of the FIFO is made up.
            assert!((2_300..=3_000).contains(&found.len()), "{}", found.len());
        }
    }
}

#[test]
fn b4_a_gap_in_the_input_is_an_xrun_and_the_input_recovers() {
    let mut packets = arrivals(4, 480, 0);
    // 100 ms are lost in the middle.
    packets.drain(200..210);
    packets[200].1.discontinuity = true;
    let done = run(4, 480, 480, packets);
    // The FIFO ran dry once, and the packet after the gap is flagged.
    assert_eq!(done.xruns, 2);
    assert!(done.heard.iter().rev().take(24_000).all(|&x| x != 0.0));
}

#[test]
fn b4_input_that_never_comes_is_silent_and_not_an_xrun() {
    let done = run(1, 480, 480, Vec::new());
    assert!(done.heard.iter().all(|&x| x == 0.0));
    assert_eq!((done.heard.len(), done.xruns), (101 * 480, 0));
}

#[test]
fn b4_a_duplex_device_joins_a_capture_and_a_render_endpoint() {
    let (mut mic, mut speakers) = (
        MockEndpoint::new("mic", Flow::Capture),
        MockEndpoint::new("speakers", Flow::Render),
    );
    // Both share a clock. The capture device's own default period is 11 ms.
    mic.log = Arc::clone(&speakers.log);
    (mic.mix.channels, mic.device.default) = (1, 110_000);
    mic.exclusive = Ok(vec![(Encoding::I16, 48_000)]);
    let frames = |n: u64| Event {
        at: n * 100_000,
        played: 480,
        ..Event::default()
    };
    speakers.script.events = (1..=20).map(frames).collect();
    let packet = |n: u64| {
        let wire = [0.5f32; 480].iter().flat_map(|x| x.to_le_bytes());
        let packet = MockPacket {
            wire: wire.collect(),
            position: (n - 1) * 480,
            ..MockPacket::default()
        };
        (n * 100_000, packet)
    };
    mic.script.arrivals = (1..=20).map(packet).collect();
    let backend = MockBackend {
        endpoints: vec![mic, speakers.clone()],
        ..MockBackend::default()
    };
    let shared = DeviceType::new(backend, WasapiMode::Shared);
    let (input, output) = (DeviceId::new("mic"), DeviceId::new("speakers"));
    let swapped = shared.try_create_duplex(&output, &input).err().unwrap();
    assert_eq!(swapped.to_device_error(), DeviceError::NotFound);

    let mut dev = shared.try_create_duplex(&input, &output).unwrap();
    assert_eq!(dev.info().name(), "speakers name + mic name");
    assert_eq!(dev.info().id().as_str(), "speakers+mic");
    assert_eq!(dev.input_channel_names().len(), 1);
    assert_eq!(dev.output_channel_names().len(), 2);
    assert_eq!(dev.available_buffer_sizes(), [144, 480]);
    let setup = AudioDeviceSetup::new(48e3, 480)
        .with_inputs(ChannelMask::first(1))
        .with_outputs(ChannelMask::first(2));
    dev.open(&setup).unwrap();
    // Capture: 5 ms, a period of 528 frames, and 2 x 528 in the FIFO.
    assert_eq!(
        (dev.input_latency(), dev.output_latency()),
        (240 + 3 * 528, 720)
    );

    let heard = Arc::new(AtomicU64::new(0));
    let count = Arc::clone(&heard);
    let callback =
        move |i: AudioBlock<'_, f32>, o: AudioBlockMut<'_, f32>, _: &mut DeviceRtCtx<'_>| {
            assert_eq!((i.channels(), o.channels()), (1, 2));
            let loud = i.channel(0).iter().filter(|&&x| x == 0.5).count();
            count.fetch_add(loud as u64, Ordering::Relaxed);
        };
    dev.start(Box::new(callback)).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while speakers.log.events.load(Ordering::Relaxed) < 20 {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(dev.stop().is_some());
    assert_eq!(dev.xrun_count(), Some(0));
    assert!(heard.load(Ordering::Relaxed) >= 15 * 480);
}

#[test]
fn b4_duplex_devices_offer_what_both_endpoints_offer() {
    let (mut mic, speakers) = (
        MockEndpoint::new("mic", Flow::Capture),
        MockEndpoint::new("speakers", Flow::Render),
    );
    mic.exclusive = Ok(vec![(Encoding::I16, 48_000), (Encoding::I16, 96_000)]);
    mic.engine.minimum = 240;
    let offer = |mode| {
        let backend = MockBackend {
            endpoints: vec![mic.clone(), speakers.clone()],
            ..MockBackend::default()
        };
        let (input, output) = (DeviceId::new("mic"), DeviceId::new("speakers"));
        let dev = DeviceType::new(backend, mode)
            .try_create_duplex(&input, &output)
            .unwrap();
        (dev.available_sample_rates(), dev.available_buffer_sizes())
    };
    let (_, sizes) = offer(WasapiMode::SharedLowLatency);
    assert_eq!(sizes, [240, 288, 336, 384, 432, 480]);
    let (rates, sizes) = offer(WasapiMode::Exclusive);
    assert_eq!(rates, [48e3]);
    assert_eq!((sizes[0], sizes.last()), (144, Some(&480)));
}
