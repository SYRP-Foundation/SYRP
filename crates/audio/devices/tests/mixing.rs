// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2: several callbacks on one device.

mod common;

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;

use common::{Backend, Probe, id, take, with_manager};
use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_device_api::{AudioCallback, DeviceRtCtx};
use syrp_devices::{AudioDeviceManager, DeviceSetup};
use syrp_loop_api::ManualLoop;

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

const FRAMES: usize = 32;

fn callback(
    mut f: impl FnMut(AudioBlock<'_, f32>, AudioBlockMut<'_, f32>) + Send + 'static,
) -> Box<dyn AudioCallback> {
    Box::new(
        move |input: AudioBlock<'_, f32>,
              output: AudioBlockMut<'_, f32>,
              _: &mut DeviceRtCtx<'_>| {
            f(input, output);
        },
    )
}

/// A manager with a device of one input and two outputs open.
fn open(lp: &ManualLoop) -> (AudioDeviceManager, Backend) {
    let backend = Backend::new("Fake", &[("A", 1, 2)]);
    let mut manager = with_manager(lp, &[&backend]);
    let setup = DeviceSetup::new(id("A")).with_buffer_size(FRAMES as u32);
    lp.with_token(|mt| {
        manager
            .initialise(mt, 1, 2, None, false, None, Some(&setup))
            .unwrap()
    });
    (manager, backend)
}

/// Runs one block without letting it allocate, and returns the output.
fn block(backend: &Backend, input: f32) -> Vec<f32> {
    let (driver, input) = (backend.driver(), [input; FRAMES]);
    let mut output = vec![9.0; 2 * FRAMES];
    syrp_rt::no_alloc(|| driver.run_block(&input, &mut output)).unwrap();
    output
}

#[test]
fn b2_outputs_are_summed_and_each_callback_sees_the_input_and_silence() {
    let lp = ManualLoop::new();
    let (mut manager, backend) = open(&lp);
    lp.with_token(|mt| {
        for gain in [0.5, 0.25, -1.0] {
            manager.add_audio_callback(
                mt,
                callback(move |input, mut output| {
                    assert!((0..2).all(|c| output.channel(c).iter().all(|&y| y == 0.0)));
                    for (y, x) in output.channel_mut(1).iter_mut().zip(input.channel(0)) {
                        *y = gain * x;
                    }
                }),
            );
        }
    });
    for _ in 0..3 {
        let output = block(&backend, 0.7);
        assert_eq!(output[..FRAMES], [0.0; FRAMES]);
        let expected = (0.5 * 0.7 + 0.25 * 0.7) + -0.7_f32;
        assert!(
            output[FRAMES..]
                .iter()
                .all(|y| (y - expected).abs() <= 1e-7)
        );
    }
}

#[test]
fn b2_callbacks_are_told_when_audio_starts_and_stops() {
    let (lp, backend) = (ManualLoop::new(), Backend::new("Fake", &[("A", 1, 2)]));
    let mut manager = with_manager(&lp, &[&backend]);
    let (early, early_log) = Probe::new(0.5);
    let (late, late_log) = Probe::new(0.25);
    let none: [&str; 0] = [];
    lp.with_token(|mt| {
        let early = manager.add_audio_callback(mt, early);
        assert_eq!(take(&early_log), none);
        let setup = DeviceSetup::new(id("A")).with_buffer_size(32);
        manager
            .initialise(mt, 1, 2, None, false, None, Some(&setup))
            .unwrap();
        assert_eq!(take(&early_log), ["start 32"]);
        let late = manager.add_audio_callback(mt, late);
        assert_eq!(take(&late_log), ["start 32"]);
        assert_eq!(block(&backend, 0.0), [0.75; 2 * FRAMES]);

        // The same settings again do not interrupt anything.
        manager.set_audio_device_setup(mt, &setup, true).unwrap();
        assert_eq!((take(&early_log), take(&late_log)), (vec![], vec![]));
        let changed = setup.with_buffer_size(64);
        manager.set_audio_device_setup(mt, &changed, true).unwrap();
        assert_eq!(take(&early_log), ["stop", "start 64"]);
        assert_eq!(take(&late_log), ["stop", "start 64"]);

        assert!(manager.remove_audio_callback(mt, early).is_some());
        assert_eq!(take(&early_log), ["stop"]);
        assert!(manager.remove_audio_callback(mt, early).is_none());
        manager.close_audio_device(mt);
        assert_eq!(take(&late_log), ["stop"]);
        assert!(manager.remove_audio_callback(mt, late).is_some());
        assert_eq!(take(&late_log), none); // it was not running
    });
}

#[test]
fn b2_callbacks_survive_unplugging() {
    let lp = ManualLoop::new();
    let (mut manager, backend) = open(&lp);
    let (probe, log) = Probe::new(0.5);
    lp.with_token(|mt| {
        manager.add_audio_callback(mt, probe);
        let setup = manager.audio_device_setup(mt);
        manager.set_audio_device_setup(mt, &setup, true).unwrap();
    });
    backend.unplug("A");
    lp.run_until_idle().unwrap();
    assert_eq!(take(&log), ["start 32", "stop"]);
    backend.plug("A", 1, 2);
    lp.run_until_idle().unwrap();
    assert_eq!(take(&log), ["start 32"]);
    assert_eq!(block(&backend, 0.0), [0.5; 2 * FRAMES]);
}

#[test]
fn b2_changes_between_blocks_are_heard_at_once_and_never_allocate() {
    let lp = ManualLoop::new();
    let (mut manager, backend) = open(&lp);
    let mut ids = Vec::new();
    // More changes than the audio thread can retire without the message thread collecting.
    for round in 1..=20 {
        lp.with_token(|mt| ids.push(manager.add_audio_callback(mt, Probe::new(1.0).0)));
        assert_eq!(block(&backend, 0.0), vec![round as f32; 2 * FRAMES]);
    }
    for left in (0..20).rev() {
        let id = ids.swap_remove(ids.len() / 2);
        lp.with_token(|mt| assert!(manager.remove_audio_callback(mt, id).is_some()));
        assert_eq!(block(&backend, 0.0), vec![left as f32; 2 * FRAMES]);
    }
}

#[test]
fn b2_removing_waits_for_the_block_in_progress() {
    let lp = ManualLoop::new();
    let (mut manager, backend) = open(&lp);
    let (entered, in_block) = mpsc::channel();
    let finished = Arc::new(AtomicBool::new(false));
    let done = Arc::clone(&finished);
    let slow = callback(move |_, _| {
        entered.send(()).unwrap();
        thread::sleep(std::time::Duration::from_millis(50));
        done.store(true, Ordering::SeqCst);
    });
    let id = lp.with_token(|mt| manager.add_audio_callback(mt, slow));
    let driver = backend.driver();
    let audio = thread::spawn(move || {
        driver
            .run_block(&[0.0; FRAMES], &mut [0.0; 2 * FRAMES])
            .unwrap();
    });
    in_block.recv().unwrap();
    lp.with_token(|mt| assert!(manager.remove_audio_callback(mt, id).is_some()));
    assert!(finished.load(Ordering::SeqCst));
    audio.join().unwrap();
}

#[test]
fn b2_adding_and_removing_while_another_thread_renders() {
    /// Panics if it is used by two threads at once, or after it was stopped.
    struct Exclusive(Arc<AtomicU32>);
    impl AudioCallback for Exclusive {
        fn process(
            &mut self,
            _: AudioBlock<'_, f32>,
            _: AudioBlockMut<'_, f32>,
            _: &mut DeviceRtCtx<'_>,
        ) {
            assert_eq!(self.0.fetch_add(1, Ordering::SeqCst), 0);
            assert_eq!(self.0.fetch_sub(1, Ordering::SeqCst), 1);
        }
        fn stopped(&mut self) {
            assert_eq!(self.0.fetch_add(100, Ordering::SeqCst), 0);
        }
    }
    let lp = ManualLoop::new();
    let (mut manager, backend) = open(&lp);
    let (driver, quit) = (backend.driver(), Arc::new(AtomicBool::new(false)));
    let quitting = Arc::clone(&quit);
    let audio = thread::spawn(move || {
        let mut output = [0.0; 2 * FRAMES];
        while !quitting.load(Ordering::Relaxed) {
            syrp_rt::no_alloc(|| driver.run_block(&[0.0; FRAMES], &mut output)).unwrap();
        }
    });
    lp.with_token(|mt| {
        for _ in 0..500 {
            let new = || Box::new(Exclusive(Arc::default()));
            let ids = [(); 3].map(|()| manager.add_audio_callback(mt, new()));
            thread::yield_now();
            for id in ids {
                assert!(manager.remove_audio_callback(mt, id).is_some());
            }
        }
    });
    quit.store(true, Ordering::Relaxed);
    audio.join().unwrap();
}

#[test]
fn b2_levels_rise_at_once_fall_smoothly_and_only_while_watched() {
    let lp = ManualLoop::new();
    let (mut manager, backend) = open(&lp);
    let (input, output) = lp.with_token(|mt| {
        let id = manager.add_audio_callback(
            mt,
            callback(|input, mut output| output.channel_mut(1)[5] = -2.0 * input.channel(0)[0]),
        );
        let meters = (manager.input_level(mt), manager.output_level(mt));
        block(&backend, 0.25);
        manager.remove_audio_callback(mt, id);
        meters
    });
    assert_eq!((input.current_level(), output.current_level()), (0.25, 0.5));

    let mut last = 0.5;
    let second = 44_100 / FRAMES;
    for _ in 0..second * 3 / 10 {
        block(&backend, 0.0);
        assert!(output.current_level() < last);
        last = output.current_level();
    }
    // After 0.3 seconds, exp(-1) of it is left.
    assert!((last - 0.5 * 0.368).abs() < 0.002, "{last}");

    // Not watched for a block: starts from silence.
    drop(output);
    block(&backend, 0.0);
    let output = lp.with_token(|mt| manager.output_level(mt));
    assert_eq!(output.current_level(), 0.0);

    block(&backend, 0.5);
    assert_eq!(input.current_level(), 0.5);
    lp.with_token(|mt| manager.close_audio_device(mt));
    assert_eq!(input.current_level(), 0.0);
}

#[test]
fn b2_the_test_sound_is_a_short_beep_syrp_choice() {
    let lp = ManualLoop::new();
    let (mut manager, backend) = open(&lp);
    lp.with_token(|mt| manager.play_test_sound(mt));
    let (mut left, mut right) = (Vec::new(), Vec::new());
    for _ in 0..44_100 / FRAMES {
        let output = block(&backend, 0.0);
        left.extend_from_slice(&output[..FRAMES]);
        right.extend_from_slice(&output[FRAMES..]);
    }
    assert_eq!(left, right);
    let (sound, rest) = left.split_at(22_050);
    assert!(rest.iter().all(|&y| y == 0.0));
    let peak = sound.iter().fold(0.0_f32, |peak, y| peak.max(y.abs()));
    assert!((0.249..=0.25).contains(&peak), "{peak}");
    let rising = sound.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0);
    assert!((218..=220).contains(&rising.count())); // 440 Hz for half a second
    assert!(
        sound[..5]
            .iter()
            .chain(&sound[22_045..])
            .all(|y| y.abs() < 0.01)
    ); // no click

    // Asked for while no device runs: not played later.
    lp.with_token(|mt| {
        manager.close_audio_device(mt);
        manager.play_test_sound(mt);
        manager.restart_last_audio_device(mt).unwrap();
    });
    assert_eq!(block(&backend, 0.0), [0.0; 2 * FRAMES]);
}

#[test]
fn b2_cpu_usage_and_xruns_are_reported() {
    let lp = ManualLoop::new();
    let (mut manager, backend) = open(&lp);
    lp.with_token(|mt| {
        assert_eq!((manager.cpu_usage(mt), manager.xrun_count(mt)), (0.0, 0));
        // Each block lasts 0.7 ms, so these take far too long.
        let slow = callback(|_, _| thread::sleep(std::time::Duration::from_millis(2)));
        manager.add_audio_callback(mt, slow);
        for _ in 0..20 {
            block(&backend, 0.0);
        }
        assert!(manager.cpu_usage(mt) > 0.05);
        assert_eq!(manager.xrun_count(mt), 0); // the backend counts, and saw none
        backend.driver().add_xrun();
        assert_eq!(manager.xrun_count(mt), 1);

        // A device that cannot count: the manager counts blocks that took too long.
        backend.counts_xruns.set(false);
        manager.close_audio_device(mt);
        assert_eq!((manager.cpu_usage(mt), manager.xrun_count(mt)), (0.0, 0));
        manager.restart_last_audio_device(mt).unwrap();
        for _ in 0..3 {
            block(&backend, 0.0);
        }
        assert_eq!(manager.xrun_count(mt), 3);
    });
}
