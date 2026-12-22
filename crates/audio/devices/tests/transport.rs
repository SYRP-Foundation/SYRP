// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B6: `AudioTransportSource`, rendered offline with exact positions.

mod common;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use common::{Backend, id, with_manager};
use syrp_audio_basics::AudioBuffer;
use syrp_audio_basics::sources::{
    AudioSource, AudioSourceChannelInfo, MemoryAudioSource, PositionableAudioSource,
};
use syrp_devices::{AudioSourcePlayer, AudioTransportSource, DeviceSetup, TransportHandle};
use syrp_events::Subscription;
use syrp_loop_api::{ManualLoop, MessageLoop};

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

/// Frame `i` of the clip is `(i + 1) / 1024`, which is exact and never silent.
fn clip(frames: usize) -> Box<MemoryAudioSource> {
    let mut buffer = AudioBuffer::new(1, frames).unwrap();
    for (i, y) in buffer.channel_mut(0).iter_mut().enumerate() {
        *y = (i + 1) as f32 / 1024.0;
    }
    Box::new(MemoryAudioSource::new(buffer, false))
}

struct Rig {
    lp: ManualLoop,
    transport: TransportHandle,
    source: AudioTransportSource,
    /// How many change messages have arrived.
    changes: Rc<Cell<u32>>,
    _subscription: Subscription,
}

impl Rig {
    /// Plays a clip of `frames` frames at `rate` on an output at 1000 Hz.
    fn new(frames: usize, rate: f64) -> Self {
        let lp = ManualLoop::new();
        let changes = Rc::new(Cell::new(0));
        let count = Rc::clone(&changes);
        let (transport, mut source, subscription) = lp.with_token(|mt| {
            let (transport, source) = AudioTransportSource::new(mt, lp.task_sender());
            transport
                .set_source(mt, Some(clip(frames)), rate, 1)
                .unwrap();
            let subscription =
                transport.add_change_listener(mt, move |_| count.set(count.get() + 1));
            (transport, source, subscription)
        });
        source.prepare_to_play(100, 1000.0);
        Rig {
            lp,
            transport,
            source,
            changes,
            _subscription: subscription,
        }
    }

    fn start(&self) {
        self.lp.with_token(|mt| self.transport.start(&self.lp, mt));
    }

    fn stop(&self) {
        self.lp.with_token(|mt| self.transport.stop(mt));
    }

    /// The next block, in units of the clip's steps: its frame numbers, counted from 1.
    fn block(&mut self, frames: usize) -> Vec<f32> {
        let mut out = AudioBuffer::new(1, frames).unwrap();
        out.channel_mut(0).fill(9.0);
        syrp_rt::no_alloc(|| {
            let mut info = AudioSourceChannelInfo::whole(out.as_block_mut());
            self.source.get_next_audio_block(&mut info);
        });
        out.channel(0).iter().map(|y| y * 1024.0).collect()
    }

    /// Lets the loop run for as long as an end can take to be noticed; returns the messages.
    fn messages(&self) -> u32 {
        self.lp.run_until_idle().unwrap();
        self.lp.advance(Duration::from_millis(20));
        self.changes.replace(0)
    }
}

fn frames(range: std::ops::Range<u32>) -> Vec<f32> {
    range.map(|i| (i + 1) as f32).collect()
}

#[test]
fn b6_a_transport_plays_from_start_to_end_with_exact_positions() {
    let mut rig = Rig::new(250, 1000.0);
    let transport = rig.transport.clone();
    assert_eq!(transport.length_in_seconds(), 0.25);
    assert_eq!(rig.source.total_length(), 250);
    assert_eq!(rig.block(100), [0.0; 100]); // not started
    assert_eq!((transport.current_position(), rig.messages()), (0.0, 0));

    rig.start();
    assert!(transport.is_playing());
    assert_eq!(rig.messages(), 1);
    rig.start(); // no news
    assert_eq!(rig.block(100), frames(0..100));
    assert_eq!(transport.current_position(), 0.1);
    assert_eq!(rig.block(100), frames(100..200));
    assert_eq!(rig.source.next_read_position(), 200);
    assert_eq!(rig.messages(), 0);

    let mut last = frames(200..250);
    last.resize(100, 0.0);
    assert_eq!(rig.block(100), last);
    assert!(!transport.is_playing() && transport.has_stream_finished());
    assert_eq!(transport.current_position(), 0.25);
    assert_eq!(rig.messages(), 1);
    assert_eq!(rig.block(100), [0.0; 100]);

    transport.set_position(0.2);
    rig.start();
    assert!(!transport.has_stream_finished());
    // It ends with the block that reaches the end, not one later.
    assert_eq!(rig.block(50), frames(200..250));
    assert!(transport.has_stream_finished());
    assert_eq!(rig.messages(), 2); // the start, then the end
}

#[test]
fn b6_stopping_fades_out_syrp_choice() {
    let mut rig = Rig::new(1000, 1000.0);
    rig.start();
    rig.block(100);
    rig.messages();
    rig.stop();
    rig.stop();
    assert!(!rig.transport.is_playing() && !rig.transport.has_stream_finished());
    assert_eq!(rig.messages(), 1);
    // A seek right after the stop does not change what fades out.
    rig.transport.set_position(0.01);
    let faded = rig.block(300);
    for (i, y) in faded.iter().enumerate() {
        let gain = 1.0 - i.min(256) as f32 / 256.0;
        assert!((y - (i + 101) as f32 * gain).abs() < 0.01, "{i}: {y}");
    }
    assert_eq!(rig.transport.current_position(), 0.01);
    assert_eq!(rig.block(10), [0.0; 10]);
    rig.start();
    assert_eq!(rig.block(10), frames(10..20));
}

#[test]
fn b6_seeking_is_exact_and_clamped() {
    let mut rig = Rig::new(500, 1000.0);
    let transport = rig.transport.clone();
    rig.start();
    for (seconds, position) in [(0.3, 0.3), (-1.0, 0.0), (f64::NAN, 0.0), (0.123, 0.123)] {
        transport.set_position(seconds);
        assert_eq!(transport.current_position(), position); // before any block
        let first = (position * 1000.0) as u32;
        assert_eq!(rig.block(10), frames(first..first + 10));
        assert_eq!(rig.source.next_read_position(), i64::from(first) + 10);
    }
    rig.source.set_next_read_position(42);
    assert_eq!(transport.current_position(), 0.042);
    assert_eq!(rig.block(10), frames(42..52));
    transport.set_position(99.0);
    assert_eq!(transport.current_position(), 0.5);
    assert_eq!(rig.block(10), [0.0; 10]);
    assert!(transport.has_stream_finished());
}

#[test]
fn b6_a_looping_source_never_finishes() {
    let mut rig = Rig::new(100, 1000.0);
    rig.transport.set_looping(true);
    rig.start();
    let twice = [frames(0..100), frames(0..50)].concat();
    assert_eq!(rig.block(150), twice);
    assert_eq!(rig.transport.current_position(), 0.05);
    assert!(rig.source.is_looping() && rig.transport.is_playing());
    // It goes on from there to the end.
    rig.source.set_looping(false);
    assert_eq!(rig.block(50), frames(50..100));
    assert!(rig.transport.has_stream_finished());
}

#[test]
fn b6_another_sample_rate_is_corrected() {
    // Two source frames for each output frame, so the output is every other value of the ramp.
    let mut rig = Rig::new(4000, 2000.0);
    let transport = rig.transport.clone();
    assert_eq!(transport.length_in_seconds(), 2.0);
    assert_eq!(rig.source.total_length(), 2000);
    rig.start();
    transport.set_position(0.5);
    rig.block(500); // past the filter's start at a value other than 0
    assert_eq!(transport.current_position(), 1.0);
    assert_eq!(rig.source.next_read_position(), 1000);
    for (i, y) in rig.block(100).into_iter().enumerate() {
        let expected = (2001 + 2 * i) as f32;
        assert!((y / expected - 1.0).abs() < 1e-3, "{i}: {y} for {expected}");
    }
    // The device changes its rate: playing goes on from the same time.
    rig.source.release_resources();
    rig.source.prepare_to_play(100, 2000.0);
    assert_eq!(transport.current_position(), 1.1);
    assert_eq!(rig.block(100), frames(2200..2300)); // no resampling now
    assert_eq!(transport.current_position(), 1.15);
    transport.set_position(1.95);
    assert_eq!(rig.block(100), frames(3900..4000));
    assert!(transport.has_stream_finished());
}

#[test]
fn b6_an_uneven_ratio_ends_on_the_exact_frame() {
    let mut rig = Rig::new(48_000, 48_000.0);
    rig.source.prepare_to_play(441, 44_100.0);
    rig.start();
    assert_eq!(rig.source.total_length(), 44_100);
    for block in 1..=100 {
        assert!(rig.transport.is_playing());
        rig.block(441);
        let position = rig.transport.current_position();
        assert!((position - f64::from(block) * 0.01).abs() < 1e-9);
    }
    assert!(rig.transport.has_stream_finished());
}

#[test]
fn b6_the_gain_ramps_over_one_block() {
    let mut rig = Rig::new(1000, 1000.0);
    rig.transport.set_gain(0.5);
    rig.start(); // at that gain
    assert_eq!(rig.block(4), [0.5, 1.0, 1.5, 2.0]);
    rig.transport.set_gain(1.0);
    assert_eq!(rig.block(4), [2.5, 0.625 * 6.0, 0.75 * 7.0, 0.875 * 8.0]);
    assert_eq!(rig.block(4), [9.0, 10.0, 11.0, 12.0]);
}

#[test]
fn b6_changing_the_source_stops_and_gives_the_last_one_back() {
    let mut rig = Rig::new(1000, 1000.0);
    rig.start();
    rig.block(100);
    rig.messages();
    let (lp, transport) = (&rig.lp, &rig.transport);
    lp.with_token(|mt| {
        let old = transport.set_source(mt, Some(clip(50)), 0.0, 1).unwrap();
        assert_eq!(old.unwrap().total_length(), 1000);
    });
    assert!(!transport.is_playing() && transport.current_position() == 0.0);
    assert_eq!(transport.length_in_seconds(), 0.05); // at the output's rate
    assert_eq!(rig.messages(), 1);
    rig.start();
    assert_eq!(rig.block(20), frames(0..20));
    rig.lp.with_token(|mt| {
        let transport = &rig.transport;
        assert!(transport.set_source(mt, Some(clip(1)), 0.0, 257).is_err());
        assert!(transport.is_playing()); // nothing changed
        assert!(transport.set_source(mt, None, 0.0, 0).unwrap().is_some());
        transport.start(&rig.lp, mt);
        assert!(!transport.is_playing());
    });
    assert_eq!(rig.block(20), [0.0; 20]);
}

#[test]
fn b6_a_transport_on_a_device_outlives_a_restart() {
    let (lp, backend) = (ManualLoop::new(), Backend::new("Fake", &[("A", 0, 1)]));
    let mut manager = with_manager(&lp, &[&backend]);
    lp.with_token(|mt| {
        let (transport, source) = AudioTransportSource::new(mt, lp.task_sender());
        let (player, callback) = AudioSourcePlayer::new();
        player.set_source(Some(Box::new(source)));
        manager.add_audio_callback(mt, Box::new(callback));
        transport
            .set_source(mt, Some(clip(48_000)), 48_000.0, 1)
            .unwrap();
        transport.start(&lp, mt);
        let mut played = Vec::new();
        for size in [64, 128] {
            let setup = DeviceSetup::new(id("A"))
                .with_sample_rate(48_000.0)
                .with_buffer_size(size)
                .with_outputs(syrp_device_api::ChannelMask::first(1));
            manager.set_audio_device_setup(mt, &setup, true).unwrap();
            let mut output = vec![0.0; size as usize];
            let driver = backend.driver();
            syrp_rt::no_alloc(|| driver.run_block(&[], &mut output)).unwrap();
            played.extend(output.iter().map(|y| y * 1024.0));
        }
        assert_eq!(played, frames(0..192));
        assert_eq!(transport.current_position(), 192.0 / 48_000.0);
    });
}

#[test]
fn b6_the_handle_steers_while_the_audio_thread_plays() {
    let rig = Rig::new(1000, 1000.0);
    let quit = Arc::new(AtomicBool::new(false));
    let bad = Arc::new(Mutex::new(None));
    let audio = {
        let (mut source, quit, bad) = (rig.source, quit.clone(), bad.clone());
        thread::spawn(move || {
            let mut out = AudioBuffer::new(1, 32).unwrap();
            while !quit.load(Ordering::Relaxed) {
                syrp_rt::no_alloc(|| {
                    let mut info = AudioSourceChannelInfo::whole(out.as_block_mut());
                    source.get_next_audio_block(&mut info);
                });
                // Never two positions or sources in one block, unless it fades or ends.
                let y = out.channel(0);
                let fades = y[31] == 0.0 || y[31] < y[0];
                if !fades
                    && y.windows(2)
                        .any(|w| ((w[1] - w[0]) * 1024.0 - 1.0).abs() > 1e-3)
                {
                    *bad.lock().unwrap() = Some(y.to_vec());
                }
            }
        })
    };
    let transport = &rig.transport;
    for i in 0..3000_u32 {
        rig.lp.with_token(|mt| {
            transport.start(&rig.lp, mt);
            transport.set_position(f64::from(i % 900) / 1000.0);
            assert!((0.0..=1.0).contains(&transport.current_position()));
            match i % 3 {
                0 => transport.stop(mt),
                1 => drop(transport.set_source(mt, Some(clip(1000)), 0.0, 1).unwrap()),
                _ => {}
            }
        });
        rig.lp.advance(Duration::from_millis(20));
    }
    quit.store(true, Ordering::Relaxed);
    audio.join().unwrap();
    assert_eq!(*bad.lock().unwrap(), None);
}
