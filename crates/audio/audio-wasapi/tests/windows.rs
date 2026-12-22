// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Smoke tests against the real Windows endpoints. Hosted CI runners may have none, or a
//! stopped audio service, so these skip with a message instead of asserting a count.
#![cfg(windows)]

use syrp_audio_wasapi::{WasapiDeviceType, WasapiErrorKind, WasapiMode};
use syrp_device_api::{AudioDevice, AudioDeviceType, DeviceError, DeviceId};

const MODES: [WasapiMode; 3] = [
    WasapiMode::Shared,
    WasapiMode::Exclusive,
    WasapiMode::SharedLowLatency,
];

#[test]
fn b6_windows_enumeration_succeeds() {
    for mode in MODES {
        let ty = WasapiDeviceType::new(mode);
        let devices = ty.try_devices().expect("listing endpoints");
        println!("{}: {} endpoints", ty.name(), devices.len());
        let default = ty
            .try_default_device()
            .expect("finding the default endpoint");
        if let Some(id) = default {
            assert!(devices.iter().any(|d| *d.id() == id));
        }
    }
}

#[test]
fn b6_windows_devices_report_what_they_offer() {
    for mode in MODES {
        let ty = WasapiDeviceType::new(mode);
        for info in ty.try_devices().expect("listing endpoints") {
            let device = match ty.create_device(info.id()) {
                Ok(device) => device,
                Err(e) => {
                    println!("skipped {} ({}): {e}", info.name(), ty.name());
                    continue;
                }
            };
            let (rates, sizes) = (
                device.available_sample_rates(),
                device.available_buffer_sizes(),
            );
            println!(
                "{} ({}): {rates:?} Hz, {sizes:?} frames",
                info.name(),
                ty.name()
            );
            assert_eq!(device.info(), &info);
            assert_eq!(rates.is_empty(), sizes.is_empty());
            assert!(mode == WasapiMode::Exclusive || !rates.is_empty());
        }
    }
}

#[test]
fn b6_windows_an_unknown_id_is_not_found() {
    let ty = WasapiDeviceType::new(WasapiMode::Shared);
    for id in [
        "",
        "nope",
        "{0.0.0.00000000}.{00000000-0000-0000-0000-000000000000}",
    ] {
        let e = ty.create_device(&DeviceId::new(id)).unwrap_err();
        let expected = WasapiErrorKind::Contract(DeviceError::NotFound);
        assert_eq!(e.kind(), expected, "{id:?}: {e}");
    }
}
