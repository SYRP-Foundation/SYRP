//! Smoke tests against the real HAL. They run on macOS only and assume no particular hardware.
#![cfg(target_os = "macos")]

use syrp_audio_coreaudio::CoreAudioDeviceType;
use syrp_device_api::{AudioDevice, AudioDeviceType, DeviceError, DeviceId};

#[test]
fn b2_real_hal_enumerates_and_describes_every_device() {
    let ty = CoreAudioDeviceType::new().unwrap();
    for info in ty.try_devices().unwrap() {
        let dev = ty.try_create(info.id()).unwrap();
        assert_eq!(dev.info(), &info);
        println!("{info:?}");
    }
}

#[test]
fn b2_real_hal_default_device_can_be_created() {
    let ty = CoreAudioDeviceType::new().unwrap();
    match ty.try_default_device().unwrap() {
        Some(id) => assert_eq!(ty.create(&id).unwrap().info().id(), &id),
        None => println!("skipped: this machine has no default output device"),
    }
}

#[test]
fn b2_real_hal_does_not_find_an_unknown_uid() {
    let ty = CoreAudioDeviceType::new().unwrap();
    let missing = ty.create(&DeviceId::new("syrp-no-such-device"));
    assert_eq!(missing.err(), Some(DeviceError::NotFound));
}
