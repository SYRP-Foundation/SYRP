// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B4: what the driver tells the host.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use syrp_device_api::{
    AudioDevice, AudioDeviceSetup, AudioDeviceType, ChannelMask, DeviceChange,
    DeviceChangeNotifier, DeviceError, DeviceId,
};
use syrp_loop_api::{ManualLoop, MessageLoop};

use super::mock::{Script, host_turn};
use super::{Log, device, half_scale, setup};
use crate::AsioDeviceType;
use crate::host::{HOST, Message, lock};

type Changes = Arc<Mutex<Vec<DeviceChange>>>;

fn listen(ty: &AsioDeviceType, lp: &ManualLoop) -> Changes {
    let changes = Changes::default();
    let seen = Arc::clone(&changes);
    let notifier = DeviceChangeNotifier::new(lp.task_sender(), move |_mt, change| {
        lock(&seen).push(change.clone());
    });
    ty.set_change_notifier(Some(notifier));
    changes
}

/// Runs the loop until it has done something: the watcher thread posts at its own pace.
fn run_loop(lp: &ManualLoop) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while lp.run_until_idle().unwrap() == 0 {
        assert!(Instant::now() < deadline, "the driver's message never came");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn back() -> [DeviceChange; 2] {
    let id = DeviceId::new("a");
    [DeviceChange::Removed(id.clone()), DeviceChange::Added(id)]
}

#[test]
fn b4_a_change_stops_and_closes_the_device_on_the_message_thread_syrp_choice() {
    let _turn = host_turn();
    let changes_of_rate = || HOST.sample_rate_changed(44_100.0);
    let changes: [&dyn Fn(); 4] = [
        &|| assert_eq!(HOST.message(Message::ResetRequest), 1),
        &|| assert_eq!(HOST.message(Message::BufferSizeChange), 1),
        &|| assert_eq!(HOST.message(Message::LatenciesChanged), 1),
        &changes_of_rate,
    ];
    for change in changes {
        let (driver, ty, mut dev, lp) = device(Script::new(0, 2));
        let seen = listen(&ty, &lp);
        dev.open(&setup(0, 1)).unwrap();
        let log = Log::default();
        dev.start(half_scale(&log)).unwrap();
        // Drivers may send these from the audio thread.
        syrp_rt::no_alloc(change);
        assert!(
            dev.is_running(),
            "nothing stops before the message thread runs"
        );
        run_loop(&lp);
        assert_eq!(*lock(&log), ["about_to_start", "stopped"]);
        assert!(!dev.is_running());
        assert_eq!((dev.current_setup(), driver.loaded()), (None, 0));
        assert_eq!(*lock(&seen), back());
        // The handle behaves as `DeviceChange::Removed` says until it is opened again.
        assert_eq!(dev.start(half_scale(&log)), Err(DeviceError::Disconnected));
        assert!(dev.stop().is_some(), "the stopped callback is handed back");
        assert_eq!(*lock(&log), ["about_to_start", "stopped"]);
        dev.open(&setup(0, 1)).unwrap();
        dev.start(half_scale(&log)).unwrap();
    }
}

#[test]
fn b4_opening_again_reads_the_new_buffer_sizes() {
    let _turn = host_turn();
    let (driver, _ty, mut dev, lp) = device(Script::new(0, 2));
    dev.open(&setup(0, 1)).unwrap();
    driver.edit(|s| {
        (s.limits.min, s.limits.max) = (128, 128);
        s.limits.preferred = 128;
        s.latencies = (100, 200);
    });
    HOST.message(Message::BufferSizeChange);
    run_loop(&lp);
    assert_eq!(dev.open(&setup(0, 1)), Err(DeviceError::UnsupportedSetup));
    assert_eq!(dev.available_buffer_sizes(), [128]);
    let setup = AudioDeviceSetup::new(48e3, dev.preferred_buffer_size())
        .with_outputs(ChannelMask::first(1));
    dev.open(&setup).unwrap();
    assert_eq!((dev.input_latency(), dev.output_latency()), (100, 200));
}

#[test]
fn b4_a_change_sent_while_buffers_are_created_is_not_lost() {
    let _turn = host_turn();
    let mut script = Script::new(0, 2);
    script.sends_in_create = vec![Message::ResetRequest];
    let (_driver, ty, mut dev, lp) = device(script);
    let seen = listen(&ty, &lp);
    dev.open(&setup(0, 1)).unwrap();
    run_loop(&lp);
    assert_eq!(dev.current_setup(), None);
    assert_eq!(*lock(&seen), back());
}

#[test]
fn b4_a_late_change_does_not_close_a_newer_session() {
    let _turn = host_turn();
    let (_driver, ty, mut dev, lp) = device(Script::new(0, 2));
    let seen = listen(&ty, &lp);
    dev.open(&setup(0, 1)).unwrap();
    HOST.message(Message::ResetRequest);
    // Reopened after the driver's message but before the message thread handles it.
    std::thread::sleep(Duration::from_millis(50));
    dev.open(&setup(0, 1)).unwrap();
    lp.run_until_idle().unwrap();
    assert!(dev.current_setup().is_some());
    assert!(lock(&seen).is_empty());
}

#[test]
fn b4_a_change_to_the_same_rate_or_a_lost_clock_is_ignored() {
    let _turn = host_turn();
    let (_driver, _ty, mut dev, lp) = device(Script::new(0, 2));
    dev.open(&setup(0, 1)).unwrap();
    HOST.sample_rate_changed(48_000.0);
    HOST.sample_rate_changed(0.0);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(lp.run_until_idle(), Ok(0));
    assert!(dev.current_setup().is_some());
}

#[test]
fn b4_overloads_count_as_xruns_and_resyncs_are_only_counted() {
    let _turn = host_turn();
    let (_driver, _ty, mut dev, lp) = device(Script::new(0, 2));
    dev.open(&setup(0, 1)).unwrap();
    dev.start(half_scale(&Log::default())).unwrap();
    syrp_rt::no_alloc(|| {
        for _ in 0..3 {
            HOST.message(Message::Overload);
        }
        HOST.message(Message::ResyncRequest);
    });
    assert_eq!((dev.xrun_count(), dev.resync_count()), (Some(3), 1));
    assert!(dev.is_running());
    assert_eq!(lp.run_until_idle(), Ok(0));
    dev.open(&setup(0, 1)).unwrap();
    assert_eq!((dev.xrun_count(), dev.resync_count()), (Some(0), 0));
}
