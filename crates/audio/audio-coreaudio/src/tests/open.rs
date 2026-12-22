//! B3: opening, that is, negotiating a rate and a buffer size.

use std::sync::Arc;
use std::time::Duration;

use syrp_device_api::{AudioDevice, AudioDeviceSetup, ChannelMask, DeviceError, DeviceId};

use crate::hal::ObjectId;
use crate::mock::{Answer, MockDevice, MockHal};
use crate::{CoreAudioDevice, CoreAudioDeviceType, CoreAudioError};

/// Long enough that a test which has to wait for it is visibly broken.
const PATIENT: Duration = Duration::from_secs(60);

/// A stereo device at 44.1 kHz and 512 frames, after `script` has edited it.
fn device(script: impl FnOnce(&mut MockDevice)) -> (Arc<MockHal>, ObjectId, CoreAudioDevice) {
    let hal = MockHal::new();
    let mut spec = MockDevice::new("io", &[2], &[2]);
    script(&mut spec);
    let id = hal.plug(spec);
    let ty = CoreAudioDeviceType::with_hal(hal.clone());
    let mut dev = ty.try_create(&DeviceId::new("io")).unwrap();
    dev.confirm_timeout = PATIENT;
    (hal, id, dev)
}

fn setup(rate: f64, frames: u32) -> AudioDeviceSetup {
    AudioDeviceSetup::new(rate, frames).with_outputs(ChannelMask::first(2))
}

fn requests(hal: &MockHal, id: ObjectId) -> Vec<f64> {
    hal.with(id, |d| d.requests.clone()).unwrap()
}

#[test]
fn b3_open_sets_the_rate_then_the_buffer_size() {
    let (hal, id, mut dev) = device(|_| {});
    dev.open(&setup(48e3, 128)).unwrap();
    assert_eq!(requests(&hal, id), [48e3, 128.0]);
    assert_eq!(dev.current_setup(), Some(setup(48e3, 128)));
    assert_eq!(dev.output_latency(), 128);
    assert_eq!(hal.listeners(), 0);
    dev.close();
    assert_eq!(dev.current_setup(), None);
}

#[test]
fn b3_open_leaves_settings_that_already_match_alone() {
    let (hal, id, mut dev) = device(|_| {});
    dev.open(&setup(44_100.0, 512)).unwrap();
    assert!(requests(&hal, id).is_empty());
}

#[test]
fn b3_open_waits_for_the_listener_to_confirm_each_change() {
    let (hal, id, mut dev) = device(|d| {
        d.on_rate = Answer::After(Duration::from_millis(20));
        d.on_size = Answer::After(Duration::from_millis(20));
    });
    dev.open(&setup(48e3, 64)).unwrap();
    let now = hal.with(id, |d| (d.rate, d.size)).unwrap();
    assert_eq!(now, (48e3, 64));
}

#[test]
fn b3_a_setting_that_is_never_confirmed_times_out() {
    for rate_hangs in [true, false] {
        let (hal, _, mut dev) = device(|d| match rate_hangs {
            true => d.on_rate = Answer::Never,
            false => d.on_size = Answer::Never,
        });
        dev.confirm_timeout = Duration::from_millis(20);
        let setting = if rate_hangs {
            "sample rate"
        } else {
            "buffer size"
        };
        let e = dev.try_open(&setup(48e3, 64)).unwrap_err();
        assert_eq!(e, CoreAudioError::NotConfirmed { setting });
        assert_eq!(DeviceError::from(e), DeviceError::UnsupportedSetup);
        assert_eq!((dev.current_setup(), hal.listeners()), (None, 0));
    }
}

#[test]
fn b3_a_rate_the_device_rejects_is_unsupported_and_closes_it() {
    let (_, _, mut dev) = device(|d| d.on_rate = Answer::Refuse(-50));
    dev.open(&setup(44_100.0, 512)).unwrap();
    let e = dev.try_open(&setup(48e3, 512)).unwrap_err();
    assert_eq!(e.os_status(), Some(-50));
    assert_eq!(dev.current_setup(), None);
    let e = dev.open(&setup(48e3, 512)).unwrap_err();
    assert_eq!(e, DeviceError::UnsupportedSetup);
}

#[test]
fn b3_a_setup_the_device_does_not_list_changes_nothing() {
    let (hal, id, mut dev) = device(|_| {});
    let channels = |s: AudioDeviceSetup| s.with_inputs(ChannelMask::default().with(4));
    for (bad, code) in [
        (setup(96e3, 128), "SYRP-DEVICE-0102"),
        (setup(f64::NAN, 128), "SYRP-DEVICE-0102"),
        (setup(48e3, 100), "SYRP-DEVICE-0103"),
        (channels(setup(48e3, 128)), "SYRP-DEVICE-0104"),
    ] {
        let e = dev.try_open(&bad).unwrap_err();
        assert_eq!(syrp_error::Diagnostic::code(&e).as_str(), code, "{e}");
        assert_eq!(dev.open(&bad), Err(DeviceError::UnsupportedSetup));
    }
    assert!(requests(&hal, id).is_empty());
}

#[test]
fn b3_opening_a_device_that_has_gone_is_disconnected() {
    let (hal, id, mut dev) = device(|_| {});
    hal.unplug(id);
    let e = dev.open(&setup(44_100.0, 512)).unwrap_err();
    assert_eq!(e, DeviceError::Disconnected);
}
