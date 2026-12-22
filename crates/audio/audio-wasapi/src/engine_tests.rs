// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Conversion and processing-loop tests against scripted streams, named after the behaviours
//! of WP-2.2-08.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_device_api::{AudioCallback, ChannelMask, DeviceError, DeviceRtCtx};

use crate::convert::{decode, encode};
use crate::endpoint::Flow;
use crate::engine::{Engine, EngineConfig};
use crate::format::{Encoding, WireFormat};
use crate::mock::{Event, Log, MockPacket, MockStream, Script};

const MS: u64 = 10_000;

fn format(encoding: Encoding, channels: u16, rate: u32) -> WireFormat {
    WireFormat {
        encoding,
        channels,
        rate,
        speakers: 0,
    }
}

fn config(flow: Flow, format: WireFormat, block: u32, period: u32) -> EngineConfig {
    EngineConfig {
        flow,
        format,
        active: ChannelMask::first(u32::from(format.channels)),
        block,
        period,
        exclusive: false,
    }
}

/// Records what each callback got, without allocating.
struct Recorder {
    calls: Vec<(u64, usize)>,
    input: Vec<f32>,
    ramp: f32,
}

impl Recorder {
    fn new() -> Self {
        Recorder {
            calls: Vec::with_capacity(4_096),
            input: Vec::with_capacity(65_536),
            ramp: 0.0,
        }
    }
}

impl AudioCallback for Recorder {
    /// Records channel 0 of the input, and plays a ramp of 1/32768 per frame on every channel.
    fn process(
        &mut self,
        input: AudioBlock<'_, f32>,
        mut output: AudioBlockMut<'_, f32>,
        rt: &mut DeviceRtCtx<'_>,
    ) {
        assert_eq!(input.frames(), output.frames());
        self.calls.push((rt.sample_position(), input.frames()));
        if input.channels() > 0 {
            self.input.extend_from_slice(input.channel(0));
        }
        let start = self.ramp;
        for channel in output.split_channels_mut() {
            assert!(
                channel.iter().all(|&x| x == 0.0),
                "the output starts silent"
            );
            for (i, x) in channel.iter_mut().enumerate() {
                *x = start + i as f32 / 32_768.0;
            }
            self.ramp = start + channel.len() as f32 / 32_768.0;
        }
    }
}

struct Run {
    recorder: Recorder,
    log: Arc<Log>,
    xruns: u64,
}

/// Runs a whole script with every pass under the allocation guard.
fn run(config: EngineConfig, capacity: u32, events: Vec<Event>) -> Run {
    let passes = events.len();
    let log = Arc::new(Log::default());
    log.written.lock().unwrap().reserve(1 << 20);
    let script = Script {
        events,
        then_fail: None,
        ..Script::default()
    };
    let stream = MockStream::new(config.format, capacity, script, Arc::clone(&log));
    let xruns = Arc::new(AtomicU64::new(0));
    let mut engine = Engine::new(stream, config, Arc::clone(&xruns)).unwrap();
    let mut recorder = Recorder::new();
    syrp_rt::no_alloc(|| {
        engine.start(&mut recorder).unwrap();
        for _ in 0..passes {
            engine.pass(&mut recorder).unwrap();
        }
    });
    engine.stop().unwrap();
    Run {
        recorder,
        log,
        xruns: xruns.load(Ordering::Relaxed),
    }
}

/// Render events `period_ms` apart that play what `played` says.
fn render_events(count: u64, period_ms: u64, played: impl Fn(u64) -> u32) -> Vec<Event> {
    let event = |i| Event {
        at: (i + 1) * period_ms * MS,
        played: played(i),
        ..Event::default()
    };
    (0..count).map(event).collect()
}

#[test]
fn b3_every_encoding_round_trips_and_clips() {
    let samples = [0.0, 0.5, -0.5, 1.0 / 32_768.0, -1.0, 2.0, -2.0, f32::NAN];
    let clipped = [0.0, 0.5, -0.5, 1.0 / 32_768.0, -1.0, 1.0, -1.0, 0.0];
    for encoding in Encoding::PREFERENCE {
        let f = format(encoding, 1, 48_000);
        let mut wire = vec![0xAA; samples.len() * usize::from(encoding.bytes())];
        let block = AudioBlock::new(&samples, 1, 8, 8).unwrap();
        encode(&block, &[0], &f, &mut wire);
        let mut back = [9.0f32; 8];
        let mut out = AudioBlockMut::new(&mut back, 1, 8, 8).unwrap();
        decode(&wire, &f, &[0], &mut out);
        if encoding == Encoding::F32 {
            assert_eq!(back[..7], samples[..7], "floats pass through unclipped");
            continue;
        }
        let step = (0.5f32).powi(i32::from(encoding.valid_bits()) - 1);
        for (got, want) in back.iter().zip(clipped) {
            assert!((got - want).abs() <= step, "{encoding:?}: {got} for {want}");
        }
    }
}

#[test]
fn b3_integer_layouts_are_little_endian() {
    let block = AudioBlock::new(&[0.5f32], 1, 1, 1).unwrap();
    let bytes = |encoding: Encoding| {
        let mut wire = vec![0; usize::from(encoding.bytes())];
        encode(&block, &[0], &format(encoding, 1, 48_000), &mut wire);
        wire
    };
    assert_eq!(bytes(Encoding::I16), [0x00, 0x40]);
    assert_eq!(bytes(Encoding::I24), [0x00, 0x00, 0x40]);
    assert_eq!(bytes(Encoding::I24In32), [0x00, 0x00, 0x00, 0x40]);
    assert_eq!(bytes(Encoding::I32), [0x00, 0x00, 0x00, 0x40]);
}

#[test]
fn b3_active_channels_land_on_their_wire_channels() {
    let f = format(Encoding::I16, 4, 48_000);
    let block = AudioBlock::new(&[0.25f32, 0.25, 0.5, 0.5], 2, 2, 2).unwrap();
    let mut wire = [0xAA; 16];
    encode(&block, &[1, 3], &f, &mut wire);
    let frame = [0, 0, 0, 0x20, 0, 0, 0, 0x40];
    assert_eq!(wire, [frame, frame].concat()[..]);
    let mut back = [0.0f32; 2];
    let mut out = AudioBlockMut::new(&mut back, 1, 2, 2).unwrap();
    decode(&wire, &f, &[3], &mut out);
    assert_eq!(back, [0.5, 0.5]);
}

#[test]
fn b3_shared_render_keeps_one_period_queued_without_allocating() {
    let f = format(Encoding::F32, 2, 48_000);
    let done = run(
        config(Flow::Render, f, 480, 480),
        960,
        render_events(50, 10, |_| 480),
    );
    assert_eq!(done.log.starved.load(Ordering::Relaxed), 0);
    assert_eq!(done.xruns, 0);
    // One block before the start, then one per event, with no gap in the positions.
    let expected: Vec<_> = (0..51).map(|i| (i * 480, 480)).collect();
    assert_eq!(done.recorder.calls, expected);
    let written = done.log.written.lock().unwrap();
    let frames = written.chunks_exact(8).enumerate();
    for (i, frame) in frames {
        let want = (i as f32 / 32_768.0).to_le_bytes();
        assert_eq!(
            (&frame[..4], &frame[4..]),
            (&want[..], &want[..]),
            "frame {i}"
        );
    }
}

#[test]
fn b3_blocks_need_not_divide_the_engine_period() {
    // (rate, block, period): short blocks, long blocks, and an uneven converted period.
    for (rate, block, period) in [(48_000, 144, 480), (44_100, 480, 441), (22_050, 480, 221)] {
        let f = format(Encoding::F32, 2, rate);
        let played = |i: u64| {
            if rate == 22_050 {
                220 + (i % 2) as u32
            } else {
                period
            }
        };
        let events = render_events(200, 10, played);
        let done = run(
            config(Flow::Render, f, block, period),
            period + block,
            events,
        );
        assert_eq!(done.log.starved.load(Ordering::Relaxed), 0, "{rate} Hz");
        assert_eq!(done.xruns, 0);
        assert!(
            done.recorder
                .calls
                .iter()
                .all(|&(_, n)| n == block as usize)
        );
    }
}

#[test]
fn b3_exclusive_render_fills_the_whole_buffer_at_each_event() {
    let f = format(Encoding::I24, 2, 48_000);
    let exclusive = EngineConfig {
        exclusive: true,
        ..config(Flow::Render, f, 160, 160)
    };
    let events = (1..=9).map(|i| Event {
        at: i * 33_333,
        played: 160,
        ..Event::default()
    });
    let done = run(exclusive, 160, events.collect());
    assert_eq!(done.recorder.calls.len(), 10);
    assert!(done.recorder.calls.iter().all(|&(_, n)| n == 160));
    assert_eq!(
        (done.log.starved.load(Ordering::Relaxed), done.xruns),
        (0, 0)
    );
}

#[test]
fn b3_a_missed_period_counts_one_xrun_and_moves_the_position() {
    let f = format(Encoding::F32, 2, 48_000);
    // Late by half a period, then three periods without an event, then on time again.
    let events = [10, 25, 30, 60, 70].map(|ms| Event {
        at: ms * MS,
        played: 480,
        ..Event::default()
    });
    let done = run(config(Flow::Render, f, 480, 480), 960, events.into());
    assert_eq!(done.xruns, 1);
    let positions: Vec<_> = done.recorder.calls.iter().map(|c| c.0 / 480).collect();
    assert_eq!(positions, [0, 1, 2, 3, 6, 7]);
}

fn packet(position: u64, frames: u64, discontinuity: bool) -> MockPacket {
    let samples = (position..position + frames).flat_map(|i| (i as i16).to_le_bytes());
    MockPacket {
        wire: samples.collect(),
        position,
        discontinuity,
        silent: false,
    }
}

#[test]
fn b3_capture_splits_packets_and_counts_discontinuities() {
    let f = format(Encoding::I16, 1, 48_000);
    let events = vec![
        Event {
            // Flagged because the stream has just started: not an xrun.
            packets: vec![packet(0, 480, true), packet(480, 100, false)],
            ..Event::default()
        },
        Event::default(), // an event without data
        Event {
            packets: vec![packet(700, 200, true)], // 120 frames lost
            ..Event::default()
        },
        Event {
            packets: vec![MockPacket {
                silent: true,
                ..packet(900, 10, false)
            }],
            ..Event::default()
        },
    ];
    let done = run(config(Flow::Capture, f, 256, 480), 960, events);
    assert_eq!(done.xruns, 1);
    let expected = [(0, 256), (256, 224), (480, 100), (700, 200), (900, 10)];
    assert_eq!(done.recorder.calls, expected);
    let heard: Vec<_> = done
        .recorder
        .input
        .iter()
        .map(|x| (x * 32_768.0) as u64)
        .collect();
    let captured = (0..580).chain(700..900).chain([0; 10]);
    assert_eq!(heard, captured.collect::<Vec<_>>());
}

#[test]
fn b3_a_packet_larger_than_the_endpoint_buffer_counts_an_xrun() {
    let f = format(Encoding::I16, 1, 48_000);
    let events = vec![Event {
        packets: vec![packet(0, 500, false), packet(500, 10, false)],
        ..Event::default()
    }];
    let done = run(config(Flow::Capture, f, 480, 480), 480, events);
    assert_eq!(done.xruns, 1);
    // The 20 frames that did not fit still move the position.
    assert_eq!(done.recorder.calls, [(0, 480), (500, 10)]);
}

#[test]
fn b3_a_silent_event_line_reports_a_lost_endpoint() {
    let f = format(Encoding::F32, 2, 48_000);
    let script = Script {
        events: Vec::new(),
        then_fail: Some(0x8889_0004),
        ..Script::default()
    };
    let stream = MockStream::new(f, 960, script, Arc::default());
    let config = config(Flow::Capture, f, 480, 480);
    let mut engine = Engine::new(stream, config, Arc::default()).unwrap();
    let mut recorder = Recorder::new();
    engine.start(&mut recorder).unwrap();
    let e = engine.pass(&mut recorder).unwrap_err();
    assert_eq!(e.to_device_error(), DeviceError::Disconnected);
}

#[test]
fn b3_an_endpoint_buffer_smaller_than_a_block_is_refused() {
    let f = format(Encoding::F32, 2, 48_000);
    let stream = MockStream::new(f, 479, Script::default(), Arc::default());
    let refused = Engine::new(stream, config(Flow::Render, f, 480, 480), Arc::default());
    assert_eq!(
        refused.err().unwrap().to_device_error(),
        DeviceError::UnsupportedSetup
    );
}
