//! B3: the running device, driven by the mock's IO clock.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Duration;

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_device_api::{
    AudioCallback, AudioDevice, AudioDeviceSetup, ChannelMask, DeviceError, DeviceRtCtx,
};

use crate::CoreAudioError;
use crate::mock::Cycle;
use crate::tests::{device, setup};

/// Reports its life cycle, and copies input channel `k` to output channel `k`.
pub(super) struct Probe(Sender<&'static str>);

impl AudioCallback for Probe {
    fn about_to_start(&mut self, _: &AudioDeviceSetup) {
        let _ = self.0.send("about_to_start");
    }

    fn process(
        &mut self,
        input: AudioBlock<'_, f32>,
        mut output: AudioBlockMut<'_, f32>,
        _: &mut DeviceRtCtx<'_>,
    ) {
        for ch in 0..input.channels().min(output.channels()) {
            output.channel_mut(ch).copy_from_slice(input.channel(ch));
        }
    }

    fn stopped(&mut self) {
        let _ = self.0.send("stopped");
    }
}

pub(super) fn probe() -> (Box<Probe>, Receiver<&'static str>) {
    let (tx, rx) = channel();
    (Box::new(Probe(tx)), rx)
}

pub(super) fn seen(rx: &Receiver<&'static str>) -> Vec<&'static str> {
    rx.try_iter().collect()
}

/// A callback that only sees the context and the block's shape.
fn on_block(mut f: impl FnMut(&DeviceRtCtx<'_>, usize) + Send + 'static) -> Box<dyn AudioCallback> {
    Box::new(
        move |_: AudioBlock<'_, f32>, o: AudioBlockMut<'_, f32>, rt: &mut DeviceRtCtx<'_>| {
            f(rt, o.frames());
        },
    )
}

/// Positions and lengths of the blocks for cycles of these sizes and times.
fn blocks(buffer: u32, cycles: &[(usize, Option<f64>)]) -> Vec<(u64, usize)> {
    let (hal, id, mut dev) = device(|_| {});
    dev.open(&setup(48e3, buffer)).unwrap();
    // Room for every block, so that recording one does not allocate.
    let (tx, rx) = std::sync::mpsc::sync_channel(64);
    dev.start(on_block(move |rt, frames| {
        assert_eq!(rt.sample_rate(), 48e3);
        tx.try_send((rt.sample_position(), frames)).unwrap();
    }))
    .unwrap();
    let gate = &hal.running(id)[0];
    for (frames, time) in cycles {
        Cycle::new(&[2], &[2], *frames).run(gate, *time);
    }
    rx.try_iter().collect()
}

#[test]
fn b3_active_channels_map_across_interleaved_and_separate_streams() {
    let (hal, id, mut dev) = device(|d| {
        d.input.streams = vec![2, 1, 1];
        d.output.streams = vec![1, 3];
    });
    let mask = |channels: [u32; 2]| {
        channels
            .iter()
            .fold(ChannelMask::default(), |m, c| m.with(*c))
    };
    let s = AudioDeviceSetup::new(48e3, 16)
        .with_inputs(mask([1, 3]))
        .with_outputs(mask([0, 2]));
    dev.open(&s).unwrap();
    dev.start(probe().0).unwrap();
    let mut cycle = Cycle::new(&[2, 1, 1], &[1, 3], 16);
    cycle.run(&hal.running(id)[0], Some(0.0));
    for f in 0..16 {
        let ramp = f as f32;
        // Output 0 is the first stream; output 2 is the middle of the interleaved second one.
        assert_eq!(cycle.output[0].0[f], 200.0 + ramp);
        assert_eq!(cycle.output[1].0[3 * f..][..3], [0.0, 400.0 + ramp, 0.0]);
    }
}

#[test]
fn b3_output_is_silent_before_process_and_on_inactive_channels() {
    let (hal, id, mut dev) = device(|_| {});
    dev.open(&setup(48e3, 32)).unwrap();
    dev.start(on_block(|_, _| {})).unwrap();
    let mut cycle = Cycle::new(&[2], &[2], 32);
    cycle.run(&hal.running(id)[0], Some(0.0));
    assert!(cycle.output[0].0.iter().all(|s| *s == 0.0));
}

#[test]
fn b3_missing_and_switched_off_streams_read_as_silence() {
    let (hal, id, mut dev) = device(|_| {});
    let s = setup(48e3, 16).with_inputs(ChannelMask::first(2));
    dev.open(&s).unwrap();
    dev.start(probe().0).unwrap();
    let gate = &hal.running(id)[0];
    let mut cycle = Cycle::new(&[2], &[2], 16);
    cycle.play(|i, o| {
        let mut off = i[0];
        off.data = std::ptr::null_mut();
        // SAFETY: the lists describe the cycle's own buffers, or none.
        unsafe {
            gate.run(&[off], o, None);
            gate.run(&[], o, None);
        }
    });
    assert!(cycle.output[0].0.iter().all(|s| *s == 0.0));
}

#[test]
fn b3_sample_position_follows_the_hal_and_counts_dropped_blocks() {
    let at = |t: f64| (64, Some(1000.0 + t));
    let got = blocks(64, &[at(0.0), at(64.0), at(256.0), (64, None), at(384.0)]);
    let positions: Vec<u64> = got.iter().map(|b| b.0).collect();
    assert_eq!(positions, [0, 64, 256, 320, 384]);
}

#[test]
fn b3_sample_position_never_goes_back_syrp_choice() {
    let got = blocks(64, &[(64, Some(5e6)), (64, Some(0.0)), (64, Some(64.0))]);
    assert_eq!(got, [(0, 64), (64, 64), (128, 64)]);
}

#[test]
fn b3_a_cycle_longer_than_the_buffer_size_is_split_syrp_choice() {
    let got = blocks(64, &[(150, Some(0.0)), (10, Some(150.0))]);
    assert_eq!(got, [(0, 64), (64, 64), (128, 22), (150, 10)]);
}

#[test]
fn b3_split_cycles_keep_every_sample_in_place() {
    let (hal, id, mut dev) = device(|_| {});
    dev.open(&setup(48e3, 16).with_inputs(ChannelMask::first(2)))
        .unwrap();
    dev.start(probe().0).unwrap();
    let mut cycle = Cycle::new(&[2], &[2], 40);
    cycle.run(&hal.running(id)[0], None);
    assert_eq!(cycle.output[0].0, cycle.input[0].0);
}

#[test]
fn b3_stop_hands_the_callback_back_and_removes_the_io_procedure() {
    let (hal, id, mut dev) = device(|_| {});
    dev.open(&setup(48e3, 64)).unwrap();
    let (cb, rx) = probe();
    dev.start(cb).unwrap();
    assert_eq!(
        (dev.is_running(), seen(&rx)),
        (true, vec!["about_to_start"])
    );
    let gate = hal.running(id).remove(0);
    assert!(dev.stop().is_some());
    assert_eq!((dev.is_running(), seen(&rx)), (false, vec!["stopped"]));
    assert!(hal.running(id).is_empty() && dev.stop().is_none());
    // A cycle that was already on its way plays silence.
    let mut cycle = Cycle::new(&[2], &[2], 64);
    cycle.run(&gate, None);
    assert!(cycle.output[0].0.iter().all(|s| *s == 0.0));
    // The device is still open, so it can start again.
    dev.start(probe().0).unwrap();
}

#[test]
fn b3_stop_waits_for_the_cycle_under_way() {
    let (hal, id, mut dev) = device(|_| {});
    dev.open(&setup(48e3, 64)).unwrap();
    let inside = Arc::new(Barrier::new(2));
    let (entered, (tx, rx)) = (Arc::clone(&inside), channel());
    dev.start(on_block(move |_, _| {
        entered.wait();
        thread::sleep(Duration::from_millis(30));
        tx.send(()).unwrap();
    }))
    .unwrap();
    let gate = hal.running(id).remove(0);
    let io = thread::spawn(move || {
        let play = |i: &[_], o: &[_]| {
            // SAFETY: the lists describe the cycle's own buffers.
            unsafe { gate.run(i, o, None) }
        };
        Cycle::new(&[2], &[2], 64).play(play);
    });
    inside.wait();
    assert!(dev.stop().is_some());
    assert_eq!(
        rx.try_recv(),
        Ok(()),
        "stop returned while process was running"
    );
    io.join().unwrap();
}

#[test]
fn b3_start_checks_its_state() {
    let (hal, id, mut dev) = device(|_| {});
    let (cb, rx) = probe();
    assert_eq!(dev.start(cb), Err(DeviceError::NotOpen));
    assert!(seen(&rx).is_empty());
    dev.open(&setup(48e3, 64)).unwrap();
    dev.start(probe().0).unwrap();
    assert_eq!(dev.start(probe().0), Err(DeviceError::AlreadyRunning));
    dev.close();
    assert!(hal.running(id).is_empty() && dev.current_setup().is_none());
}

#[test]
fn b3_start_needs_the_object_that_was_opened() {
    let (hal, id, mut dev) = device(|_| {});
    dev.open(&setup(48e3, 64)).unwrap();
    let same = hal.with(id, |d| d.clone()).unwrap();
    hal.unplug(id);
    assert_eq!(dev.start(probe().0), Err(DeviceError::Disconnected));
    hal.plug(same);
    assert_eq!(dev.start(probe().0), Err(DeviceError::Disconnected));
    dev.open(&setup(48e3, 64)).unwrap();
    dev.start(probe().0).unwrap();
}

#[test]
fn b3_a_refused_start_tells_the_callback_it_stopped() {
    let (_, _, mut dev) = device(|d| d.refuse_start = Some(-50));
    dev.open(&setup(48e3, 64)).unwrap();
    let (cb, rx) = probe();
    assert_eq!(dev.try_start(cb).unwrap_err().os_status(), Some(-50));
    assert_eq!(seen(&rx), ["about_to_start", "stopped"]);
    assert!(!dev.is_running());
}

#[test]
fn b3_streams_that_are_not_float_are_refused() {
    let (_, _, mut dev) = device(|d| d.float = false);
    dev.open(&setup(48e3, 64)).unwrap();
    let (cb, rx) = probe();
    assert_eq!(dev.try_start(cb), Err(CoreAudioError::NotFloat));
    assert!(seen(&rx).is_empty());
}

#[test]
fn b3_a_panicking_callback_plays_silence_until_stopped_syrp_choice() {
    let (hal, id, mut dev) = device(|_| {});
    dev.open(&setup(48e3, 64)).unwrap();
    dev.start(on_block(|_, _| panic!("expected by this test")))
        .unwrap();
    let gate = hal.running(id).remove(0);
    for _ in 0..2 {
        let mut cycle = Cycle::new(&[2], &[2], 64);
        // SAFETY: the lists describe the cycle's own buffers.
        cycle.play(|i, o| unsafe { gate.run(i, o, None) });
        assert!(cycle.output[0].0.iter().all(|s| *s == 0.0));
    }
    assert!(dev.is_running() && dev.stop().is_some());
}

#[test]
fn b3_overloads_count_as_xruns_since_opening() {
    let (hal, id, mut dev) = device(|_| {});
    assert_eq!(dev.xrun_count(), None);
    dev.open(&setup(48e3, 64)).unwrap();
    assert_eq!(dev.xrun_count(), Some(0));
    hal.overload(id);
    hal.overload(id);
    assert_eq!(dev.xrun_count(), Some(2));
    dev.open(&setup(48e3, 64)).unwrap();
    assert_eq!(dev.xrun_count(), Some(0));
}

#[test]
fn b3_dropping_a_running_device_stops_it() {
    let (hal, id, mut dev) = device(|_| {});
    dev.open(&setup(48e3, 64)).unwrap();
    let (cb, rx) = probe();
    dev.start(cb).unwrap();
    drop(dev);
    assert_eq!(seen(&rx), ["about_to_start", "stopped"]);
    assert!(hal.running(id).is_empty());
}
