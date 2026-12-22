// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Device-type and device tests against the mock endpoint, named after the behaviours of
//! WP-2.2-08.

use syrp_device_api::{
    AudioDevice, AudioDeviceSetup, AudioDeviceType, ChannelMask, DeviceError, DeviceId,
};

use crate::device::{Device, DeviceType};
use crate::endpoint::Flow;
use crate::mock::{MockBackend, MockEndpoint};
use crate::{WasapiErrorKind, WasapiMode};

const NOT_RUNNING: u32 = 0x8889_0010;

fn device_type(mode: WasapiMode) -> DeviceType<MockBackend> {
    let backend = MockBackend {
        endpoints: vec![
            MockEndpoint::new("mic", Flow::Capture),
            MockEndpoint::new("speakers", Flow::Render),
        ],
        default_render: Some("speakers"),
        ..MockBackend::default()
    };
    DeviceType::new(backend, mode)
}

fn device(mode: WasapiMode, endpoint: MockEndpoint) -> Device<MockBackend> {
    let id = DeviceId::new(endpoint.id);
    let backend = MockBackend {
        endpoints: vec![endpoint],
        ..MockBackend::default()
    };
    DeviceType::new(backend, mode).try_create(&id).unwrap()
}

#[test]
fn b2_each_mode_names_its_device_type() {
    let names = [
        (WasapiMode::Shared, "WASAPI shared"),
        (WasapiMode::Exclusive, "WASAPI exclusive"),
        (WasapiMode::SharedLowLatency, "WASAPI shared low-latency"),
    ];
    for (mode, name) in names {
        assert_eq!(device_type(mode).name(), name);
    }
}

#[test]
fn b2_devices_are_render_then_capture_endpoints() {
    let ty = device_type(WasapiMode::Shared);
    let devices = ty.devices();
    let listed: Vec<_> = devices
        .iter()
        .map(|d| (d.id().as_str(), d.name()))
        .collect();
    assert_eq!(listed, [("speakers", "speakers name"), ("mic", "mic name")]);
    assert_eq!(ty.default_device(), Some(DeviceId::new("speakers")));
}

#[test]
fn b2_system_failures_reach_inherent_methods_and_empty_the_trait_lists() {
    let backend = MockBackend {
        broken: Some(NOT_RUNNING),
        ..MockBackend::default()
    };
    let ty = DeviceType::new(backend, WasapiMode::Shared);
    let kind = ty.try_devices().unwrap_err().kind();
    assert_eq!(kind, WasapiErrorKind::ServiceNotRunning);
    assert!(ty.devices().is_empty());
    assert!(ty.try_default_device().is_err());
    assert_eq!(ty.default_device(), None);
    let created = ty.create(&DeviceId::new("speakers")).err();
    assert_eq!(created, Some(DeviceError::Disconnected));
}

#[test]
fn b2_create_needs_an_active_endpoint() {
    let ty = device_type(WasapiMode::Shared);
    let speakers = ty.create(&DeviceId::new("speakers")).unwrap();
    assert_eq!(speakers.info().name(), "speakers name");
    assert_eq!(speakers.output_channel_names(), ["Output 1", "Output 2"]);
    assert!(speakers.input_channel_names().is_empty());
    let mic = ty.create(&DeviceId::new("mic")).unwrap();
    assert_eq!(mic.input_channel_names(), ["Input 1", "Input 2"]);
    assert!(mic.output_channel_names().is_empty());
    let missing = ty.create(&DeviceId::new("gone")).err();
    assert_eq!(missing, Some(DeviceError::NotFound));
}

#[test]
fn b2_open_refuses_what_the_device_does_not_offer() {
    let mut dev = device(WasapiMode::Shared, MockEndpoint::new("e", Flow::Render));
    let good = AudioDeviceSetup::new(48e3, 480);
    let refused = [
        AudioDeviceSetup::new(48_000.5, 480),
        AudioDeviceSetup::new(48e3, 481),
        good.with_outputs(ChannelMask::first(3)),
        good.with_inputs(ChannelMask::first(1)),
    ];
    for setup in refused {
        assert_eq!(dev.open(&setup), Err(DeviceError::UnsupportedSetup));
        assert_eq!(dev.current_setup(), None);
    }
}
