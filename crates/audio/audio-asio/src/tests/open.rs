// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3: opening, closing and the one-device rule.

use std::sync::mpsc;

use syrp_device_api::{AudioDevice, AudioDeviceSetup, AudioDeviceType, ChannelMask, DeviceError};
use syrp_device_api::{DeviceId, DeviceInfo};
use syrp_loop_api::ManualLoop;

use super::mock::{MockDriver, Script, driver_error, host_turn};
use super::{Log, device, device_type, half_scale, setup};
use crate::AsioErrorKind as Kind;
use crate::host::HOST;

#[test]
fn b3_open_creates_buffers_for_the_active_channels_and_close_unloads_the_driver() {
    let _turn = host_turn();
    let mut script = Script::new(2, 2);
    script.buffer_latency = true;
    let (driver, _ty, mut dev, _lp) = device(script);
    dev.open(&setup(0b10, 0b11)).unwrap();
    assert_eq!(
        driver.take_calls(),
        ["set_sample_rate 48000", "create_buffers 4"]
    );
    assert_eq!(dev.current_setup(), Some(setup(0b10, 0b11)));
    // Asked again with the buffers in place.
    assert_eq!((dev.input_latency(), dev.output_latency()), (14, 24));
    dev.close();
    assert_eq!(driver.take_calls(), ["dispose_buffers"]);
    assert_eq!((dev.current_setup(), driver.loaded()), (None, 0));
    dev.close();
    // The rate is right already, so it is not set again.
    dev.open(&setup(0, 1)).unwrap();
    assert_eq!(driver.take_calls(), ["create_buffers 4"]);
}

#[test]
fn b3_setups_the_driver_lacks_are_refused_and_leave_the_device_closed() {
    let _turn = host_turn();
    let (driver, _ty, mut dev, _lp) = device(Script::new(1, 2));
    let outs = ChannelMask::first(2);
    for bad in [
        AudioDeviceSetup::new(96_000.0, 4).with_outputs(outs),
        AudioDeviceSetup::new(48_000.0, 5).with_outputs(outs),
        setup(0b10, 0b01),
        setup(0b01, 0b100),
        setup(0, 0),
    ] {
        dev.open(&setup(0, 1)).unwrap();
        assert_eq!(dev.open(&bad), Err(DeviceError::UnsupportedSetup));
        assert_eq!((dev.current_setup(), driver.loaded()), (None, 0));
    }
}

#[test]
fn b3_a_failing_driver_call_leaves_the_device_closed_and_the_host_free() {
    let _turn = host_turn();
    let (driver, _ty, mut dev, _lp) = device(Script::new(0, 2));
    for call in ["init", "set_sample_rate", "create_buffers", "latencies"] {
        let e = driver_error(Kind::CallFailed, -999);
        driver.edit(|s| {
            s.fail = Some((call, e));
            s.rate = 44_100.0;
        });
        assert_eq!(dev.try_open(&setup(0, 1)), Err(e), "{call}");
        assert_eq!((dev.current_setup(), driver.loaded()), (None, 0), "{call}");
    }
    driver.edit(|s| s.fail = None);
    dev.open(&setup(0, 1)).unwrap();
}

#[test]
fn b3_a_channel_with_a_type_that_cannot_be_converted_is_an_error() {
    let _turn = host_turn();
    let mut script = Script::new(0, 2);
    script.outputs[1] = None;
    let (_driver, _ty, mut dev, _lp) = device(script);
    let e = dev.try_open(&setup(0, 0b11)).unwrap_err();
    assert_eq!(e.kind(), Kind::UnsupportedSampleType);
    // The other channel still works.
    dev.open(&setup(0, 0b01)).unwrap();
}

#[test]
fn b3_a_second_device_cannot_open_while_one_is_open() {
    let _turn = host_turn();
    let lp = ManualLoop::new();
    let [a, b] = [(); 2].map(|()| MockDriver::new(Script::new(0, 2)));
    let ty = device_type(vec![("a", a), ("b", b.clone())], &lp);
    let [mut first, mut second] =
        ["a", "b"].map(|id| ty.create_device(&DeviceId::new(id)).unwrap());
    first.open(&setup(0, 1)).unwrap();
    let e = second.try_open(&setup(0, 1)).unwrap_err();
    assert_eq!(e.kind(), Kind::DeviceInUse);
    assert_eq!(
        second.show_control_panel().unwrap_err().kind(),
        Kind::DeviceInUse
    );
    assert_eq!(b.loaded(), 0);
    assert!(first.current_setup().is_some());
    drop(first);
    second.open(&setup(0, 1)).unwrap();
}

#[test]
fn b3_creating_the_open_device_again_does_not_load_its_driver_twice() {
    let _turn = host_turn();
    let (driver, ty, mut dev, _lp) = device(Script::new(1, 2));
    dev.open(&setup(0, 1)).unwrap();
    let again = ty.create(&DeviceId::new("a")).unwrap();
    assert_eq!(driver.loaded(), 1);
    assert_eq!(again.output_channel_names().len(), 2);
    assert_eq!(again.info(), &DeviceInfo::new(DeviceId::new("a"), "a"));
}

#[test]
fn b3_start_and_stop_follow_the_contract() {
    let _turn = host_turn();
    let (driver, _ty, mut dev, _lp) = device(Script::new(0, 2));
    let log = Log::default();
    assert_eq!(dev.start(half_scale(&log)), Err(DeviceError::NotOpen));
    dev.open(&setup(0, 1)).unwrap();
    driver.take_calls();
    assert!(log.lock().unwrap().is_empty());
    dev.start(half_scale(&log)).unwrap();
    assert!(dev.is_running());
    let other = Log::default();
    assert_eq!(
        dev.start(half_scale(&other)),
        Err(DeviceError::AlreadyRunning)
    );
    assert!(other.lock().unwrap().is_empty());
    assert!(dev.stop().is_some());
    assert!(!dev.is_running());
    assert!(dev.stop().is_none());
    assert_eq!(driver.take_calls(), ["start", "stop"]);
    assert_eq!(*log.lock().unwrap(), ["about_to_start", "stopped"]);
    // Still open, so it can start again; closing stops it.
    dev.start(half_scale(&log)).unwrap();
    dev.close();
    assert_eq!(driver.take_calls(), ["start", "stop", "dispose_buffers"]);
    assert_eq!(log.lock().unwrap().len(), 4);
}

#[test]
fn b3_a_driver_that_fails_to_start_gives_a_stopped_callback_and_can_retry() {
    let _turn = host_turn();
    let (driver, _ty, mut dev, _lp) = device(Script::new(0, 2));
    dev.open(&setup(0, 1)).unwrap();
    let e = driver_error(Kind::CallFailed, -999);
    driver.edit(|s| s.fail = Some(("start", e)));
    let log = Log::default();
    assert_eq!(dev.try_start(half_scale(&log)), Err(e));
    assert_eq!(*log.lock().unwrap(), ["about_to_start", "stopped"]);
    assert!(!dev.is_running());
    driver.edit(|s| s.fail = None);
    dev.start(half_scale(&log)).unwrap();
}

#[test]
fn b4_the_control_panel_opens_on_a_closed_and_on_an_open_device() {
    let _turn = host_turn();
    let (driver, _ty, mut dev, _lp) = device(Script::new(0, 2));
    dev.show_control_panel().unwrap();
    // Kept loaded, or the panel would vanish.
    assert_eq!((driver.loaded(), dev.current_setup()), (1, None));
    dev.open(&setup(0, 1)).unwrap();
    dev.show_control_panel().unwrap();
    assert_eq!(driver.loaded(), 1);
    let calls = driver.take_calls();
    assert_eq!(calls.iter().filter(|c| *c == "control_panel").count(), 2);
}

#[test]
fn b3_buffers_survive_switches_racing_with_close() {
    let _turn = host_turn();
    let (_driver, _ty, mut dev, _lp) = device(Script::new(1, 1));
    std::thread::scope(|scope| {
        let (done, stop) = mpsc::channel::<()>();
        scope.spawn(move || {
            let mut half = 0;
            while stop.try_recv() == Err(mpsc::TryRecvError::Empty) {
                HOST.buffer_switch(half);
                half = 1 - half;
            }
        });
        for _ in 0..50 {
            dev.open(&setup(1, 1)).unwrap();
            dev.start(half_scale(&Log::default())).unwrap();
            dev.close();
        }
        drop(done);
    });
}
