// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3 and B5: the period loop, recovery and duplex, all under the allocation guard.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_audio_basics::AudioBuffer;
use syrp_audio_basics::convert::SampleFormat;
use syrp_device_api::{AudioDeviceSetup, ChannelMask, DeviceRtCtx};

use super::mock::{Mock, MockPcm, Op, Sim, only};
use crate::engine::{Control, Engine};
use crate::fifo::{DriftFifo, Taken};
use crate::negotiate;
use crate::pcm::{Direction, Errno, Pcm as _};

const PERIOD: u32 = 64;

fn setup(inputs: ChannelMask, outputs: ChannelMask) -> AudioDeviceSetup {
    let setup = AudioDeviceSetup::new(48_000.0, PERIOD);
    setup.with_inputs(inputs).with_outputs(outputs)
}

fn stereo() -> ChannelMask {
    ChannelMask::first(2)
}

fn none() -> ChannelMask {
    ChannelMask::default()
}

fn engine(mock: &Mock, setup: &AudioDeviceSetup, same_card: bool) -> Engine<MockPcm> {
    let side = |direction, mask: ChannelMask| {
        (mask.count() > 0).then(|| {
            let mut pcm = mock.pcm(direction);
            let caps = pcm.caps().unwrap();
            let config = negotiate::configure(&mut pcm, &caps, mask.span(), 48_000, PERIOD);
            (pcm, config.unwrap())
        })
    };
    let capture = side(Direction::Capture, setup.inputs());
    let playback = side(Direction::Playback, setup.outputs());
    Engine::new(setup, capture, playback, same_card).unwrap()
}

/// Begins and runs `engine` for `blocks` callbacks without allocating.
fn run(
    engine: &mut Engine<MockPcm>,
    blocks: u64,
    mut f: impl FnMut(AudioBlock<'_, f32>, AudioBlockMut<'_, f32>, u64) + Send + 'static,
) -> (Result<(), Errno>, Arc<Control>) {
    let control = Arc::new(Control::default());
    let (stop, mut seen) = (Arc::clone(&control), 0);
    let mut callback =
        move |i: AudioBlock<'_, f32>, o: AudioBlockMut<'_, f32>, rt: &mut DeviceRtCtx<'_>| {
            f(i, o, rt.sample_position());
            seen += 1;
            if seen == blocks {
                stop.exit.store(true, Ordering::Release);
            }
        };
    let result = syrp_rt::no_alloc(|| {
        engine.begin()?;
        engine.run(&mut callback, &control)
    });
    (result, control)
}

fn xruns(control: &Control) -> u64 {
    control.xruns.load(Ordering::Relaxed)
}

fn floats(bytes: &[u8]) -> Vec<f32> {
    let word = |b: &[u8]| f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    bytes.chunks_exact(4).map(word).collect()
}

/// A float input whose channel `c` reads `frame + c / 2`.
fn counting(frames: usize) -> Sim {
    let mut sim = only(SampleFormat::Float32);
    for n in 0..frames {
        sim.data.extend((n as f32).to_le_bytes());
        sim.data.extend((n as f32 + 0.5).to_le_bytes());
    }
    sim
}

#[test]
fn b3_playback_prefills_silence_then_writes_every_block_in_order() {
    let mock = Mock::new(None, Some(only(SampleFormat::Float32)));
    let mut engine = engine(&mock, &setup(none(), stereo()), true);
    let (result, control) = run(&mut engine, 10, |i, mut o, position| {
        assert_eq!((i.channels(), i.frames(), o.frames()), (0, 64, 64));
        assert!(
            o.channel(0).iter().all(|s| *s == 0.0),
            "output is zeroed first"
        );
        for (n, s) in o.channel_mut(1).iter_mut().enumerate() {
            *s = (position + n as u64 + 1) as f32;
        }
    });
    assert_eq!((result, xruns(&control)), (Ok(()), 0));
    let written = floats(&mock.world().playback.as_ref().unwrap().data);
    let silence = 3 * 64 * 2;
    assert!(written[..silence].iter().all(|s| *s == 0.0));
    let right: Vec<f32> = written[silence..]
        .iter()
        .skip(1)
        .step_by(2)
        .copied()
        .collect();
    let expected: Vec<f32> = (1..=640).map(|n| n as f32).collect();
    assert_eq!(right, expected);
}

#[test]
fn b3_channel_masks_pick_channels_and_silence_the_rest() {
    let mut wide = only(SampleFormat::Float32);
    wide.caps.channels = (4, 4);
    let mock = Mock::new(Some(counting(640)), Some(wide));
    let second = none().with(1);
    let mut engine = engine(&mock, &setup(second, none().with(1).with(3)), true);
    assert!(engine.is_linked());
    let (result, _) = run(&mut engine, 5, |i, mut o, position| {
        assert_eq!((i.channels(), o.channels()), (1, 2));
        assert_eq!(i.channel(0)[0], position as f32 + 0.5);
        o.channel_mut(0).fill(1.0);
        o.channel_mut(1).fill(3.0);
    });
    assert_eq!(result, Ok(()));
    let written = floats(&mock.world().playback.as_ref().unwrap().data);
    let last = &written[written.len() - 4..];
    assert_eq!(last, [0.0, 1.0, 0.0, 3.0]);
}

#[test]
fn b3_same_card_duplex_is_linked_and_starts_once() {
    let mock = Mock::new(Some(counting(6_400)), Some(only(SampleFormat::Float32)));
    let mut engine = engine(&mock, &setup(stereo(), stereo()), true);
    let (result, control) = run(&mut engine, 100, |i, mut o, position| {
        assert_eq!(i.channel(0)[63], (position + 63) as f32);
        o.channel_mut(0).copy_from_slice(i.channel(0));
    });
    assert_eq!((result, xruns(&control)), (Ok(()), 0));
    let world = mock.world();
    let (c, p) = (
        world.capture.as_ref().unwrap(),
        world.playback.as_ref().unwrap(),
    );
    assert_eq!((c.starts, p.starts, p.linked), (1, 1, true));
}

#[test]
fn b3_latency_is_the_buffer_plus_the_drivers_own_delay() {
    let hidden = |delay| Sim {
        hidden_delay: delay,
        ..only(SampleFormat::Float32)
    };
    let mock = Mock::new(Some(hidden(7)), Some(hidden(11)));
    let both = setup(stereo(), stereo());
    let mut linked = engine(&mock, &both, true);
    assert_eq!(linked.begin(), Ok((64 + 7, 3 * 64 + 11)));
    drop(linked);
    // Across two clocks the FIFO holds one more period.
    let mut apart = engine(&mock, &both, false);
    assert_eq!(apart.begin(), Ok((2 * 64 + 7, 3 * 64 + 11)));
}

#[test]
fn b3_xruns_restart_the_stream_and_are_counted() {
    for (op, linked) in [(Op::Avail, true), (Op::Write, true), (Op::Avail, false)] {
        let mut out = only(SampleFormat::Float32);
        // Past the calls that `begin` makes.
        out.script = [(op, 20, Errno::PIPE), (op, 20, Errno::PIPE)].into();
        let mock = Mock::new(Some(counting(0)), Some(out));
        let mut engine = engine(&mock, &setup(stereo(), stereo()), linked);
        let mut last = None;
        let (result, control) = run(&mut engine, 60, move |_, _, position| {
            assert!(last.is_none_or(|l| position > l && position % 64 == 0));
            last = Some(position);
        });
        assert_eq!((result, xruns(&control)), (Ok(()), 2), "{op:?}");
        let world = mock.world();
        let (c, p) = (
            world.capture.as_ref().unwrap(),
            world.playback.as_ref().unwrap(),
        );
        assert_eq!(p.starts, 3);
        assert_eq!(
            c.starts,
            if linked { 3 } else { 1 },
            "only linked input restarts too"
        );
    }
}

#[test]
fn b3_an_input_overrun_on_its_own_clock_leaves_playback_running() {
    let mut input = counting(0);
    input.script = [(Op::Read, 10, Errno::PIPE)].into();
    let mock = Mock::new(Some(input), Some(only(SampleFormat::Float32)));
    let mut engine = engine(&mock, &setup(stereo(), stereo()), false);
    let (result, control) = run(&mut engine, 50, |_, _, _| {});
    assert_eq!((result, xruns(&control)), (Ok(()), 1));
    let world = mock.world();
    let (c, p) = (
        world.capture.as_ref().unwrap(),
        world.playback.as_ref().unwrap(),
    );
    assert_eq!((c.starts, p.starts), (2, 1));
}

#[test]
fn b3_a_suspended_device_is_resumed_or_prepared_anew() {
    let resumes = [
        (Op::Avail, 10, Errno::STRPIPE),
        (Op::Resume, 0, Errno::AGAIN),
    ];
    let refuses = [(Op::Avail, 10, Errno::STRPIPE), (Op::Resume, 0, Errno(-38))];
    for (script, prepares) in [(resumes, 1), (refuses, 2)] {
        let mut out = only(SampleFormat::Float32);
        out.script = script.into();
        let mock = Mock::new(None, Some(out));
        let mut engine = engine(&mock, &setup(none(), stereo()), true);
        let (result, control) = run(&mut engine, 30, |_, _, _| {});
        assert_eq!(
            (result, xruns(&control)),
            (Ok(()), 0),
            "a suspend is not an xrun"
        );
        assert_eq!(mock.world().playback.as_ref().unwrap().prepares, prepares);
    }
}

#[test]
fn b3_a_vanished_or_dead_stream_ends_the_loop() {
    let ending = |script: Vec<(Op, u32, Errno)>, stalled| {
        let mut out = only(SampleFormat::Float32);
        (out.script, out.stalled) = (script.into(), stalled);
        let mock = Mock::new(None, Some(out));
        let mut engine = engine(&mock, &setup(none(), stereo()), true);
        run(&mut engine, 30, |_, _, _| {}).0
    };
    assert_eq!(
        ending(vec![(Op::Avail, 9, Errno::NODEV)], false),
        Err(Errno::NODEV)
    );
    assert_eq!(
        ending(vec![(Op::Start, 0, Errno::BUSY)], false),
        Err(Errno::BUSY)
    );
    let broken = vec![(Op::Avail, 0, Errno(-5)); 11];
    assert_eq!(ending(broken, false), Err(Errno(-5)));
    // A few failures in a row are cured.
    assert_eq!(ending(vec![(Op::Avail, 0, Errno(-5)); 10], false), Ok(()));
    assert_eq!(ending(vec![], true), Err(Errno::TIMEDOUT));
}

/// Runs duplex with the input clock `ppm` off and returns what the callback read, plus xruns.
fn drifting(ppm: f64, grain: u64, blocks: u64) -> (Vec<f32>, u64) {
    let frames = blocks as usize * 64 + 4_096;
    let input = Sim {
        ppm,
        grain,
        ..counting(frames)
    };
    let mut out = only(SampleFormat::Float32);
    out.data = Vec::with_capacity(blocks as usize * 64 * 8 + 4_096);
    let mock = Mock::new(Some(input), Some(out));
    let mut engine = engine(&mock, &setup(stereo(), stereo()), false);
    assert!(!engine.is_linked());
    let seen = Arc::new(Mutex::new(Vec::new()));
    // Locked here first: a mutex may allocate on its first use.
    seen.lock().unwrap().reserve_exact(blocks as usize * 64);
    let sink = Arc::clone(&seen);
    let (_, control) = run(&mut engine, blocks, move |i, _, _| {
        sink.lock().unwrap().extend_from_slice(i.channel(0));
    });
    let seen = std::mem::take(&mut *seen.lock().unwrap());
    (seen, xruns(&control))
}

#[test]
fn b3_duplex_drift_drops_or_repeats_single_frames_syrp_choice() {
    for (ppm, grain) in [
        (500.0, 1),
        (-500.0, 1),
        (500.0, 64),
        (-500.0, 64),
        (0.0, 1),
        (0.0, 64),
    ] {
        let blocks = 4_000;
        let (seen, xruns) = drifting(ppm, grain, blocks);
        assert_eq!(xruns, 0, "{ppm} ppm");
        let start = seen.iter().position(|s| *s != 0.0).unwrap();
        let (mut dropped, mut repeated) = (0, 0);
        for pair in seen[start..].windows(2) {
            match pair[1] - pair[0] {
                1.0 => {}
                2.0 => dropped += 1,
                0.0 => repeated += 1,
                jump => panic!("a jump of {jump} frames at {ppm} ppm"),
            }
        }
        // 4000 blocks of 64 frames at 500 ppm drift by 128 frames.
        let expected = (ppm.abs() * 1e-6 * 64.0 * blocks as f64) as i32;
        let slack = 100;
        match ppm {
            0.0 => assert_eq!((dropped, repeated), (0, 0)),
            p if p > 0.0 => assert!(repeated == 0 && (dropped - expected).abs() <= slack),
            _ => assert!(dropped == 0 && (repeated - expected).abs() <= slack),
        }
    }
}

#[test]
fn b3_the_fifo_fills_first_and_refills_after_running_dry() {
    let mut fifo = DriftFifo::new(1, 64, 128).unwrap();
    let (mut src, mut out) = (
        AudioBuffer::new(1, 64).unwrap(),
        AudioBuffer::new(1, 64).unwrap(),
    );
    src.channel_mut(0).fill(1.0);
    assert!(fifo.push(&src, 64));
    out.channel_mut(0).fill(9.0);
    assert_eq!(fifo.take(&mut out), Taken::Filling);
    assert_eq!(out.channel(0), [0.0; 64], "silence, not old samples");
    assert!(fifo.push(&src, 64));
    assert_eq!((fifo.take(&mut out), fifo.len()), (Taken::Block, 64));
    // 64 left: repeats one frame per block, then runs dry.
    assert_eq!((fifo.take(&mut out), fifo.len()), (Taken::Block, 1));
    assert_eq!((fifo.take(&mut out), fifo.len()), (Taken::Dry, 0));
    assert_eq!(fifo.take(&mut out), Taken::Filling);
    // Too much input loses the oldest frames, and says so.
    for _ in 0..6 {
        assert!(fifo.push(&src, 64));
    }
    assert!(!fifo.push(&src, 64));
    assert_eq!(fifo.len(), 384);
}
