// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2: what a device type and a closed device report. B1: a build without the SDK.

use syrp_device_api::{AudioDevice, AudioDeviceType, DeviceError, DeviceId};
use syrp_loop_api::{ManualLoop, MessageLoop};

use super::device;
use super::mock::{Script, host_turn};
use crate::error::AsioError;
use crate::{AsioDeviceType, AsioErrorKind};

#[cfg(not(all(windows, feature = "asio-sdk")))]
#[test]
fn b1_creating_a_listed_driver_without_the_sdk_says_so() {
    // Usually none on a CI machine, and never any outside Windows.
    let ty = AsioDeviceType::new(ManualLoop::new().task_sender());
    for driver in ty.devices() {
        let e = ty.create_device(driver.id()).unwrap_err();
        assert_eq!(e.kind(), AsioErrorKind::BuiltWithoutSdk);
    }
}

#[test]
fn b1_an_unknown_driver_is_not_found() {
    let ty = AsioDeviceType::new(ManualLoop::new().task_sender());
    let created = ty.create(&DeviceId::new("none"));
    assert_eq!(created.err(), Some(DeviceError::NotFound));
}

#[test]
fn b2_the_type_is_named_asio_and_has_no_default_device() {
    let _turn = host_turn();
    let (_driver, ty, _dev, _lp) = device(Script::new(0, 2));
    assert_eq!(ty.name(), "ASIO");
    assert_eq!(ty.devices()[0].id(), &DeviceId::new("a"));
    assert_eq!(ty.default_device(), None);
}

#[test]
fn b2_a_device_reports_what_its_driver_offers() {
    let _turn = host_turn();
    let mut script = Script::new(2, 1);
    // 12345 is not a candidate, so the driver is never asked about it.
    script.rates = vec![96_000.0, 12_345.0, 44_100.0];
    let (driver, _ty, dev, _lp) = device(script);
    assert_eq!(dev.info().name(), "a");
    assert_eq!(dev.input_channel_names(), ["In 0", "In 1"]);
    assert_eq!(dev.output_channel_names(), ["Out 0"]);
    assert_eq!(dev.available_sample_rates(), [44_100.0, 96_000.0]);
    assert_eq!(dev.available_buffer_sizes(), [4, 8, 16, 32, 64]);
    assert_eq!(dev.preferred_buffer_size(), 16);
    assert_eq!((dev.input_latency(), dev.output_latency()), (10, 20));
    assert_eq!(driver.loaded(), 0, "a closed device keeps no driver loaded");
}

#[test]
fn b2_channels_past_the_mask_are_left_out() {
    let _turn = host_turn();
    let (_driver, _ty, dev, _lp) = device(Script::new(0, 300));
    assert_eq!(dev.output_channel_names().len(), 256);
}

#[test]
fn b2_a_driver_that_does_not_load_or_initialise_is_not_created() {
    let _turn = host_turn();
    let (driver, ty, _dev, _lp) = device(Script::new(0, 2));
    let e = AsioError::with_code(AsioErrorKind::InitFailed, "init", -1);
    driver.edit(|s| s.fail = Some(("init", e)));
    assert_eq!(ty.create_device(&DeviceId::new("a")).unwrap_err(), e);
    assert_eq!(driver.loaded(), 0);
}
#[test]
fn b2_a_driver_with_impossible_buffer_limits_is_not_created() {
    let _turn = host_turn();
    let (driver, ty, _dev, _lp) = device(Script::new(0, 2));
    driver.edit(|s| s.limits.min = -1);
    let e = ty.create_device(&DeviceId::new("a")).unwrap_err();
    assert_eq!(e.kind(), AsioErrorKind::InvalidReport);
}
