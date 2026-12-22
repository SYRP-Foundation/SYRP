//! B2: what the backend lists.

use std::sync::Arc;

use syrp_device_api::{AudioDeviceType, DeviceError, DeviceId};

use crate::mock::{BAD_OBJECT, MockDevice, MockHal};
use crate::{CoreAudioDeviceType, CoreAudioError};

fn backend(hal: &Arc<MockHal>) -> CoreAudioDeviceType {
    CoreAudioDeviceType::with_hal(hal.clone())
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
