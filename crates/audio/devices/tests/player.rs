// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B6: `AudioSourcePlayer`.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use common::{Backend, Log, id, take, with_manager};
use syrp_audio_basics::sources::{AudioSource, AudioSourceChannelInfo};
use syrp_devices::{AudioDeviceManager, AudioSourcePlayer, DeviceSetup, PlayerHandle};
use syrp_loop_api::ManualLoop;

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

const FRAMES: usize = 4;

/// Adds `level` to what it is given, and logs being prepared, released and dropped.
struct Source {
    level: f32,
    log: Log,
}

impl Source {
    fn new(level: f32) -> (Box<Self>, Log) {
        let log = Log::default();
        let source = Source {
            level,
            log: Arc::clone(&log),
        };
        (Box::new(source), log)
    }

    fn log(&self, entry: impl Into<String>) {
        self.log.lock().unwrap().push(entry.into());
    }
}

impl AudioSource for Source {
    fn prepare_to_play(&mut self, frames: usize, rate: f64) {
        self.log(format!("prepare {frames} {rate}"));
    }
    fn release_resources(&mut self) {
        self.log("release");
    }
    fn get_next_audio_block(&mut self, info: &mut AudioSourceChannelInfo<'_>) {
        for channel in 0..info.channels() {
            for y in info.channel_mut(channel) {
                *y += self.level;
            }
        }
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        self.log("drop");
    }
}

fn setup(frames: usize) -> DeviceSetup {
    DeviceSetup::new(id("A"))
        .with_sample_rate(48_000.0)
        .with_buffer_size(frames as u32)
}

/// A player on a device with one input and two outputs.
fn play(lp: &ManualLoop) -> (AudioDeviceManager, Backend, PlayerHandle) {
    let backend = Backend::new("Fake", &[("A", 1, 2)]);
    let mut manager = with_manager(lp, &[&backend]);
    let (player, callback) = AudioSourcePlayer::new();
    lp.with_token(|mt| {
        manager.add_audio_callback(mt, Box::new(callback));
        manager
            .initialise(mt, 1, 2, None, false, None, Some(&setup(64)))
            .unwrap();
    });
    (manager, backend, player)
}

/// Runs one block with an input of `input` and returns both output channels.
fn block(backend: &Backend, input: f32) -> [Vec<f32>; 2] {
    let (driver, input) = (backend.driver(), [input; 64]);
    let mut output = vec![9.0; 2 * 64];
    syrp_rt::no_alloc(|| driver.run_block(&input, &mut output)).unwrap();
    let right = output.split_off(64);
    [output, right]
}

#[test]
fn b6_a_player_plays_its_source_and_prepares_it_off_the_audio_thread() {
    let lp = ManualLoop::new();
    let (mut manager, backend, player) = play(&lp);
    assert_eq!(block(&backend, 0.0), [[0.0; 64], [0.0; 64]]);

    let ((first, log1), (second, log2)) = (Source::new(0.5), Source::new(0.25));
    assert!(player.set_source(Some(first)).is_none());
    assert_eq!(take(&log1), ["prepare 64 48000"]); // before it plays
    assert_eq!(block(&backend, 0.0), [[0.5; 64], [0.5; 64]]);

    let old = player.set_source(Some(second)).unwrap();
    assert_eq!(take(&log2), ["prepare 64 48000"]);
    assert_eq!(take(&log1), ["release"]);
    assert_eq!(block(&backend, 0.0), [[0.25; 64], [0.25; 64]]);
    drop(old);
    assert_eq!(take(&log1), ["drop"]);

    lp.with_token(|mt| {
        manager
            .set_audio_device_setup(mt, &setup(128), true)
            .unwrap();
        assert_eq!(take(&log2), ["release", "prepare 128 48000"]);
        manager.close_audio_device(mt);
        assert_eq!(take(&log2), ["release"]);
        // Without a device, sources come and go untouched.
        let (third, log3) = Source::new(1.0);
        drop(player.set_source(Some(third)));
        assert_eq!(take(&log2), ["drop"]);
        assert!(player.has_source());
        manager.restart_last_audio_device(mt).unwrap();
        assert_eq!(take(&log3), ["prepare 128 48000"]);
        drop(player.set_source(None));
        assert_eq!(take(&log3), ["release", "drop"]);
        assert!(!player.has_source());
    });
}

#[test]
fn b6_a_new_gain_is_reached_over_one_block() {
    let (player, mut callback) = AudioSourcePlayer::new();
    player.set_source(Some(Source::new(1.0).0));
    player.set_gain(0.5);
    callback.prepare_to_play(48_000.0, FRAMES); // starts at the gain set before
    let mut render = || {
        use syrp_audio_api::{AudioBlock, AudioBlockMut};
        use syrp_device_api::{AudioCallback, DeviceRtCtx};
        let mut out = [0.0; 2 * FRAMES];
        syrp_rt::no_alloc(|| {
            let input = AudioBlock::new(&[], 0, FRAMES, FRAMES).unwrap();
            let output = AudioBlockMut::new(&mut out, 2, FRAMES, FRAMES).unwrap();
            callback.process(input, output, &mut DeviceRtCtx::new(0, 48_000.0));
        });
        assert_eq!(out[..FRAMES], out[FRAMES..]);
        [out[0], out[1], out[2], out[3]]
    };
    assert_eq!(render(), [0.5; 4]);
    player.set_gain(1.5);
    assert_eq!(player.gain(), 1.5);
    assert_eq!(render(), [0.5, 0.75, 1.0, 1.25]);
    assert_eq!(render(), [1.5; 4]);
    player.set_gain(0.0);
    assert_eq!(render(), [1.5, 1.125, 0.75, 0.375]);
    assert_eq!(render(), [0.0; 4]);

    // Nothing to ramp while nothing plays.
    drop(player.set_source(None));
    player.set_gain(1.0);
    assert_eq!(render(), [0.0; 4]);
    player.set_source(Some(Source::new(1.0).0));
    assert_eq!(render(), [1.0; 4]);
}

#[test]
fn b6_a_source_can_process_the_input_syrp_choice() {
    let lp = ManualLoop::new();
    let (_manager, backend, player) = play(&lp);
    player.set_source(Some(Source::new(0.25).0));
    // The device has one input; the second channel starts silent.
    assert_eq!(block(&backend, 0.5), [[0.75; 64], [0.25; 64]]);
    drop(player.set_source(None));
    assert_eq!(block(&backend, 0.5), [[0.0; 64], [0.0; 64]]);
}

#[test]
fn b6_sources_can_be_swapped_while_playing() {
    let lp = ManualLoop::new();
    let (_manager, backend, player) = play(&lp);
    let sources = [0.25, 0.5].map(|level| Source::new(level).0 as Box<dyn AudioSource>);
    let [first, mut spare] = sources;
    player.set_source(Some(first));
    let (quit, failure) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(None)));
    let audio = {
        let (driver, quit, failure) = (backend.driver(), quit.clone(), failure.clone());
        thread::spawn(move || {
            let mut output = [0.0; 128];
            while !quit.load(Ordering::Relaxed) {
                syrp_rt::no_alloc(|| driver.run_block(&[0.0; 64], &mut output)).unwrap();
                // One source or the other for a whole block, never silence.
                let whole = output.iter().all(|y| *y == output[0]);
                if !(whole && (output[0] == 0.25 || output[0] == 0.5)) {
                    *failure.lock().unwrap() = Some(output);
                }
            }
        })
    };
    for _ in 0..5_000 {
        spare = player.set_source(Some(spare)).unwrap();
    }
    quit.store(true, Ordering::Relaxed);
    audio.join().unwrap();
    assert_eq!(*failure.lock().unwrap(), None);
}
