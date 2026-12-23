//! B2: what the backend lists, and what a device reports about itself.

use std::sync::Arc;

use syrp_device_api::{AudioDevice, AudioDeviceType, ChannelMask, DeviceError, DeviceId};

use crate::mock::{BAD_OBJECT, MockDevice, MockHal, Side};
use crate::{CoreAudioDevice, CoreAudioDeviceType, CoreAudioError};

fn backend(hal: &Arc<MockHal>) -> CoreAudioDeviceType {
    CoreAudioDeviceType::with_hal(hal.clone())
}

fn device(hal: &Arc<MockHal>, uid: &str) -> CoreAudioDevice {
    backend(hal).try_create(&DeviceId::new(uid)).unwrap()
}

#[test]
fn b2_type_name_is_the_documented_one() {
    assert_eq!(backend(&MockHal::new()).name(), "CoreAudio");
}

#[test]
fn b2_lists_devices_with_streams_by_uid_and_name() {
    let hal = MockHal::new();
    hal.plug(MockDevice::new("mic", &[1], &[]));
    hal.plug(MockDevice::new("control-only", &[], &[]));
    hal.plug(MockDevice::new("empty-stream", &[0], &[]));
    let mut unnamed = MockDevice::new("speaker", &[], &[2]);
    unnamed.name = String::new();
    hal.plug(unnamed);
    let listed: Vec<_> = backend(&hal)
        .devices()
        .iter()
        .map(|i| (i.id().to_string(), i.name().to_owned()))
        .collect();
    let want = [("mic", "mic name"), ("speaker", "speaker")];
    assert_eq!(listed, want.map(|(u, n)| (u.to_owned(), n.to_owned())));
}

#[test]
fn b2_a_failed_list_is_an_error_inherently_and_empty_through_the_trait() {
    let hal = MockHal::new();
    hal.plug(MockDevice::new("mic", &[1], &[]));
    hal.fail_list(-50);
    let ty = backend(&hal);
    assert!(ty.devices().is_empty());
    let e = ty.try_devices().unwrap_err();
    assert_eq!(e.os_status(), Some(-50));
}

#[test]
fn b2_default_device_follows_the_system_default_output() {
    let hal = MockHal::new();
    let ty = backend(&hal);
    assert_eq!(ty.default_device(), None);
    let a = hal.plug(MockDevice::new("a", &[], &[2]));
    let b = hal.plug(MockDevice::new("b", &[], &[2]));
    hal.set_default(Some(a));
    assert_eq!(ty.default_device(), Some(DeviceId::new("a")));
    hal.set_default(Some(b));
    assert_eq!(ty.default_device(), Some(DeviceId::new("b")));
    hal.unplug(b);
    assert_eq!(ty.default_device(), None);
    let e = ty.try_default_device().unwrap_err();
    assert_eq!(e.os_status(), Some(BAD_OBJECT));
}

#[test]
fn b2_create_needs_a_listed_device() {
    let hal = MockHal::new();
    hal.plug(MockDevice::new("control-only", &[], &[]));
    let ty = backend(&hal);
    for uid in ["nope", "control-only"] {
        let id = DeviceId::new(uid);
        assert_eq!(ty.create(&id).err(), Some(DeviceError::NotFound));
        let e = ty.try_create(&id).unwrap_err();
        assert_eq!(e, CoreAudioError::Device(DeviceError::NotFound));
    }
}

#[test]
fn b2_channels_come_from_the_stream_configuration_and_keep_driver_names() {
    let hal = MockHal::new();
    let mut spec = MockDevice::new("io", &[2, 1], &[2]);
    spec.input.names = vec!["Mic L".into(), "Mic R".into(), "S/PDIF".into()];
    spec.output.names = vec!["Main L".into(), "Main R".into()];
    hal.plug(spec);
    let dev = device(&hal, "io");
    assert_eq!(dev.input_channel_names(), ["Mic L", "Mic R", "S/PDIF"]);
    assert_eq!(dev.output_channel_names(), ["Main L", "Main R"]);
}

#[test]
fn b2_unnamed_channels_are_numbered_from_one_syrp_choice() {
    let hal = MockHal::new();
    let mut spec = MockDevice::new("io", &[2], &[2]);
    spec.input.names = vec![String::new(), "Line".into()];
    spec.output.names = vec!["  ".into()];
    hal.plug(spec);
    let dev = device(&hal, "io");
    assert_eq!(dev.input_channel_names(), ["Input 1", "Line"]);
    assert_eq!(dev.output_channel_names(), ["Output 1", "Output 2"]);
}

#[test]
fn b2_channels_past_the_widest_mask_are_not_reported_syrp_choice() {
    let hal = MockHal::new();
    hal.plug(MockDevice::new("wide", &[], &[200, u32::MAX]));
    let names = device(&hal, "wide").output_channel_names();
    assert_eq!(names.len(), ChannelMask::MAX_CHANNELS as usize);
}

#[test]
fn b2_discrete_rates_are_listed_ascending_once() {
    let hal = MockHal::new();
    let mut spec = MockDevice::new("d", &[], &[2]);
    spec.ranges = vec![(96e3, 96e3), (44_100.0, 44_100.0), (96e3, 96e3)];
    hal.plug(spec);
    assert_eq!(device(&hal, "d").available_sample_rates(), [44_100.0, 96e3]);
}

#[test]
fn b2_rate_ranges_offer_their_ends_and_common_rates_syrp_choice() {
    let hal = MockHal::new();
    let mut spec = MockDevice::new("d", &[], &[2]);
    spec.ranges = vec![(40e3, 50e3), (f64::NAN, 0.0)];
    hal.plug(spec);
    let rates = device(&hal, "d").available_sample_rates();
    assert_eq!(rates, [40e3, 44_100.0, 48e3, 50e3]);
}

#[test]
fn b2_buffer_sizes_are_powers_of_two_and_the_range_ends_syrp_choice() {
    let hal = MockHal::new();
    for (uid, range, want) in [
        ("a", (14, 100), vec![14, 16, 32, 64, 100]),
        ("b", (512, 512), vec![512]),
        ("c", (0, 4), vec![1, 2, 4]),
        ("d", (8, 4), vec![]),
    ] {
        let mut spec = MockDevice::new(uid, &[], &[2]);
        spec.sizes = range;
        hal.plug(spec);
        assert_eq!(
            device(&hal, uid).available_buffer_sizes(),
            want,
            "{range:?}"
        );
    }
}

#[test]
fn b2_latency_sums_device_safety_stream_and_buffer() {
    let hal = MockHal::new();
    let mut spec = MockDevice::new("io", &[2], &[2, 2]);
    spec.input = Side {
        latency: 10,
        safety: 20,
        stream_latencies: vec![3],
        ..spec.input
    };
    spec.output = Side {
        latency: 100,
        safety: 200,
        stream_latencies: vec![1, 7],
        ..spec.output
    };
    spec.size = 256;
    hal.plug(spec);
    let dev = device(&hal, "io");
    assert_eq!(dev.input_latency(), 10 + 20 + 3 + 256);
    assert_eq!(dev.output_latency(), 100 + 200 + 7 + 256);
}

#[test]
fn b2_a_side_without_channels_has_no_latency() {
    let hal = MockHal::new();
    let mut spec = MockDevice::new("out", &[], &[2]);
    spec.input.latency = 99;
    hal.plug(spec);
    assert_eq!(device(&hal, "out").input_latency(), 0);
}

#[test]
fn b2_a_device_is_found_again_by_uid_after_replugging() {
    let hal = MockHal::new();
    let id = hal.plug(MockDevice::new("usb", &[], &[2]));
    let dev = device(&hal, "usb");
    hal.unplug(id);
    assert!(dev.output_channel_names().is_empty());
    assert_eq!(dev.output_latency(), 0);
    let again = hal.plug(MockDevice::new("usb", &[], &[4]));
    assert_ne!(id, again);
    assert_eq!(dev.output_channel_names().len(), 4);
}
