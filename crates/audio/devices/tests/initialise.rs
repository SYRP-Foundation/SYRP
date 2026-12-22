// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1: `initialise`.

mod common;

use common::{Backend, id, open_device, with_manager};
use syrp_device_api::{ChannelMask, DeviceError};
use syrp_devices::{DeviceSetup, DevicesError};
use syrp_loop_api::ManualLoop;

#[test]
fn b1_initialise_opens_the_default_device_with_the_channels_needed() {
    let (lp, empty) = (ManualLoop::new(), Backend::new("Empty", &[]));
    let backend = Backend::new("Full", &[("Built-in", 1, 2), ("USB", 8, 6)]);
    let mut manager = with_manager(&lp, &[&empty, &backend]);
    lp.with_token(|mt| {
        manager
            .initialise(mt, 2, 1, None, true, None, None)
            .unwrap();
        assert_eq!(open_device(&manager, mt).as_deref(), Some("Built-in"));
        assert_eq!(manager.current_device_type(mt).unwrap().name(), "Full");
        let setup = manager.audio_device_setup(mt);
        assert_eq!(setup.inputs(), Some(ChannelMask::first(1))); // all it has
        assert_eq!(setup.outputs(), Some(ChannelMask::first(1)));

        // Later defaults have the same limits.
        manager
            .set_audio_device_setup(mt, &DeviceSetup::new(id("USB")), true)
            .unwrap();
        assert_eq!(
            manager.audio_device_setup(mt).inputs(),
            Some(ChannelMask::first(2))
        );
    });
}

#[test]
fn b1_initialise_without_devices_is_an_error() {
    let (lp, empty) = (ManualLoop::new(), Backend::new("Empty", &[]));
    for backends in [&[][..], &[&empty]] {
        let mut manager = with_manager(&lp, backends);
        lp.with_token(|mt| {
            let result = manager.initialise(mt, 2, 2, None, true, None, None);
            assert_eq!(result, Err(DevicesError::NoDevice));
            assert!(manager.current_device(mt).is_none());
        });
    }
}

#[test]
fn b1_initialise_prefers_a_device_whose_name_matches() {
    let lp = ManualLoop::new();
    let first = Backend::new("First", &[("Built-in", 0, 2)]);
    let second = Backend::new("Second", &[("Other", 0, 2), ("USB Interface", 0, 2)]);
    let mut manager = with_manager(&lp, &[&first, &second]);
    lp.with_token(|mt| {
        for (pattern, expected) in [
            ("usb*", "USB Interface"),
            ("USB", "USB Interface"), // no match: the default of the now current type
            ("built?in", "Built-in"),
        ] {
            if pattern == "USB" {
                manager
                    .set_audio_device_setup(mt, &DeviceSetup::default(), false)
                    .unwrap();
            }
            manager
                .initialise(mt, 0, 2, None, true, Some(pattern), None)
                .unwrap();
            let expected = if pattern == "USB" { "Other" } else { expected };
            assert_eq!(
                open_device(&manager, mt).as_deref(),
                Some(expected),
                "{pattern}"
            );
        }
    });
}

#[test]
fn b1_initialise_with_a_preferred_setup() {
    let lp = ManualLoop::new();
    let first = Backend::new("First", &[("Built-in", 0, 2)]);
    let second = Backend::new("Second", &[("USB", 0, 2)]);
    let mut manager = with_manager(&lp, &[&first, &second]);
    lp.with_token(|mt| {
        // The name is ignored next to a setup, and a setup without a device means the default.
        let setup = DeviceSetup::default().with_buffer_size(64);
        manager
            .initialise(mt, 0, 2, None, false, Some("USB"), Some(&setup))
            .unwrap();
        assert_eq!(open_device(&manager, mt).as_deref(), Some("Built-in"));
        assert_eq!(manager.audio_device_setup(mt).buffer_size(), 64);

        let setup = DeviceSetup::new(id("USB")).with_sample_rate(96_000.0);
        manager
            .initialise(mt, 0, 2, None, false, None, Some(&setup))
            .unwrap();
        assert_eq!(open_device(&manager, mt).as_deref(), Some("USB"));
        assert_eq!(manager.audio_device_setup(mt).sample_rate(), 96_000.0);

        let bad = DeviceSetup::new(id("Gone"));
        manager
            .initialise(mt, 0, 2, None, true, None, Some(&bad))
            .unwrap();
        assert_eq!(open_device(&manager, mt).as_deref(), Some("USB")); // the current type's

        let result = manager.initialise(mt, 0, 2, None, false, None, Some(&bad));
        assert_eq!(result, Err(DevicesError::Device(DeviceError::NotFound)));
        assert!(manager.current_device(mt).is_none());
    });
}
