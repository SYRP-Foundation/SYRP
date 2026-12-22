// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B5: device-lab tests against a real driver, on Windows with the `asio-sdk` feature.
//!
//! The lab names the driver in `SYRP_LAB_ASIO_DRIVER` (its registry name; the first one listed
//! if unset) and connects its first output to its first input with a cable.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_device_api::{
    AudioDevice, AudioDeviceSetup, AudioDeviceType, ChannelMask, DeviceChange,
    DeviceChangeNotifier, DeviceRtCtx,
};
use syrp_loop_api::{ManualLoop, MessageLoop};

use super::mock::host_turn;
use crate::host::{HOST, Message, lock};
use crate::{AsioDevice, AsioDeviceType};

const PULSE_AT: u64 = 48_000;

fn lab_device(lp: &ManualLoop) -> (AsioDeviceType, AsioDevice) {
    let ty = AsioDeviceType::new(lp.task_sender());
    let wanted = std::env::var("SYRP_LAB_ASIO_DRIVER").ok();
    let drivers = ty.devices();
    let driver = drivers
        .iter()
        .find(|d| wanted.as_deref().is_none_or(|name| d.name() == name))
        .expect("the lab has an ASIO driver");
    let dev = ty.create_device(driver.id()).unwrap();
    (ty, dev)
}

fn lab_setup(dev: &AsioDevice) -> AudioDeviceSetup {
    AudioDeviceSetup::new(48_000.0, dev.preferred_buffer_size())
        .with_inputs(ChannelMask::first(1))
        .with_outputs(ChannelMask::first(1))
}

/// Starts a silent stream and returns its block counter.
fn run_silence(dev: &mut AsioDevice) -> Arc<AtomicU32> {
    let blocks = Arc::new(AtomicU32::new(0));
    let count = Arc::clone(&blocks);
    dev.try_start(Box::new(
        move |_: AudioBlock<'_, f32>, _: AudioBlockMut<'_, f32>, _: &mut DeviceRtCtx<'_>| {
            count.fetch_add(1, Ordering::Relaxed);
        },
    ))
    .unwrap();
    blocks
}

/// Runs the message loop until the device has gone and come back.
fn wait_for_change(ty: &AsioDeviceType, lp: &ManualLoop, dev: &AsioDevice, limit: Duration) {
    let changes = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&changes);
    let notifier = DeviceChangeNotifier::new(lp.task_sender(), move |_mt, change| {
        lock(&seen).push(change.clone());
    });
    ty.set_change_notifier(Some(notifier));
    let id = dev.info().id().clone();
    let deadline = Instant::now() + limit;
    while !lock(&changes).contains(&DeviceChange::Added(id.clone())) {
        assert!(Instant::now() < deadline, "the driver reported no change");
        lp.run_until_idle().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
#[ignore = "device-lab"]
fn b5_lab_loopback_latency_is_within_a_buffer_of_the_reported_one() {
    let _turn = host_turn();
    let lp = ManualLoop::new();
    let (_ty, mut dev) = lab_device(&lp);
    let setup = lab_setup(&dev);
    dev.try_open(&setup).unwrap();
    let arrived = Arc::new(AtomicU64::new(0));
    let heard = Arc::clone(&arrived);
    dev.try_start(Box::new(
        move |input: AudioBlock<'_, f32>,
              mut out: AudioBlockMut<'_, f32>,
              rt: &mut DeviceRtCtx<'_>| {
            let start = rt.sample_position();
            for (at, sample) in (start..).zip(out.channel_mut(0)) {
                *sample = if at == PULSE_AT { 0.9 } else { 0.0 };
            }
            let pulse = input.channel(0).iter().position(|s| s.abs() > 0.1);
            if let (Some(at), 0) = (pulse, heard.load(Ordering::Relaxed)) {
                heard.store(start + at as u64, Ordering::Relaxed);
            }
        },
    ))
    .unwrap();
    std::thread::sleep(Duration::from_secs(3));
    dev.stop();
    let arrived = arrived.load(Ordering::Relaxed);
    assert!(arrived > PULSE_AT, "no pulse: is the loopback cable in?");
    let measured = arrived - PULSE_AT;
    let reported = u64::from(dev.input_latency() + dev.output_latency());
    assert!(
        measured.abs_diff(reported) <= u64::from(setup.buffer_size()),
        "measured {measured} frames, reported {reported}"
    );
}

#[test]
#[ignore = "device-lab"]
fn b5_lab_a_buffer_size_set_in_the_control_panel_while_running_reopens() {
    let _turn = host_turn();
    let lp = ManualLoop::new();
    let (ty, mut dev) = lab_device(&lp);
    dev.try_open(&lab_setup(&dev)).unwrap();
    run_silence(&mut dev);
    println!("Choose another buffer size in the driver's window within a minute.");
    let before = dev.preferred_buffer_size();
    dev.show_control_panel().unwrap();
    wait_for_change(&ty, &lp, &dev, Duration::from_secs(60));
    assert!(!dev.is_running());
    // A closed device still has the old values, so ask the driver through a new one.
    let (_ty, mut dev) = lab_device(&lp);
    assert_ne!(dev.preferred_buffer_size(), before);
    dev.try_open(&lab_setup(&dev)).unwrap();
    let blocks = run_silence(&mut dev);
    std::thread::sleep(Duration::from_secs(1));
    assert!(blocks.load(Ordering::Relaxed) > 0);
}

#[test]
#[ignore = "device-lab"]
fn b5_lab_the_device_reopens_after_a_driver_reset() {
    let _turn = host_turn();
    let lp = ManualLoop::new();
    let (ty, mut dev) = lab_device(&lp);
    let setup = lab_setup(&dev);
    dev.try_open(&setup).unwrap();
    run_silence(&mut dev);
    std::thread::sleep(Duration::from_millis(500));
    // What the driver would send; no driver can be made to send it on demand.
    HOST.message(Message::ResetRequest);
    wait_for_change(&ty, &lp, &dev, Duration::from_secs(10));
    dev.try_open(&setup).unwrap();
    let blocks = run_silence(&mut dev);
    std::thread::sleep(Duration::from_secs(1));
    assert!(blocks.load(Ordering::Relaxed) > 0);
}
