// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1: opening, changing, closing and following devices.

mod common;

use std::cell::Cell;
use std::rc::Rc;

use common::{Backend, id, open_device, with_manager};
use syrp_device_api::{AudioDevice, ChannelMask, DeviceError};
use syrp_devices::{DeviceSetup, DevicesError};
use syrp_error::Diagnostic;
use syrp_loop_api::ManualLoop;

fn backend() -> Backend {
    Backend::new("First", &[("Built-in", 1, 2), ("USB", 8, 6)])
}

#[test]
fn b1_types_are_listed_in_order_and_their_names_are_unique() {
    let (lp, first) = (ManualLoop::new(), backend());
    let second = Backend::new(common::SECOND, &[]);
    let mut manager = with_manager(&lp, &[&first, &second]);
    lp.with_token(|mt| {
        let names: Vec<_> = manager
            .device_types(mt)
            .iter()
            .map(|t| t.name().to_owned())
            .collect();
        assert_eq!(names, ["First", "Second"]);
        assert!(manager.current_device_type(mt).is_none());
        let error = manager
            .add_device_type(mt, Box::new(backend()))
            .unwrap_err();
        assert_eq!(error.code().as_str(), "SYRP-DEVICE-0602");
        let error = manager
            .set_current_device_type(mt, "ASIO", true)
            .unwrap_err();
        assert_eq!(error.code().as_str(), "SYRP-DEVICE-0600");
    });
}

#[test]
fn b1_a_setup_fills_in_defaults_and_changes_one_setting_at_a_time_syrp_choice() {
    let (lp, backend) = (ManualLoop::new(), backend());
    let mut manager = with_manager(&lp, &[&backend]);
    lp.with_token(|mt| {
        let setup = DeviceSetup::new(id("USB")).with_outputs(ChannelMask::from_low_bits(0b101));
        manager.set_audio_device_setup(mt, &setup, true).unwrap();
        let used = manager.audio_device_setup(mt);
        // The defaults are the first rate from 44.1 kHz up and the first size from 480 up. No
        // `initialise` asked for input channels, so there are none.
        assert_eq!(
            used,
            DeviceSetup::new(id("USB"))
                .with_sample_rate(44_100.0)
                .with_buffer_size(512)
                .with_inputs(ChannelMask::default())
                .with_outputs(ChannelMask::from_low_bits(0b101))
        );
        assert_eq!(manager.current_device_type(mt).unwrap().name(), "First");

        let changed = used.clone().with_sample_rate(96_000.0);
        manager.set_audio_device_setup(mt, &changed, true).unwrap();
        assert_eq!(manager.audio_device_setup(mt), changed);
        assert_eq!(open_device(&manager, mt).as_deref(), Some("USB"));

        // No device in the setup: none is open.
        let none = changed.with_device(None);
        manager.set_audio_device_setup(mt, &none, true).unwrap();
        assert!(manager.current_device(mt).is_none());
        assert_eq!(manager.audio_device_setup(mt), DeviceSetup::default());
    });
}

#[test]
fn b1_a_setup_that_cannot_work_leaves_the_device_alone() {
    let (lp, backend) = (ManualLoop::new(), backend());
    let mut manager = with_manager(&lp, &[&backend]);
    lp.with_token(|mt| {
        let good = DeviceSetup::new(id("USB"));
        manager.set_audio_device_setup(mt, &good, true).unwrap();
        let before = manager.audio_device_setup(mt);
        for (bad, error) in [
            (DeviceSetup::new(id("Gone")), DeviceError::NotFound),
            (
                good.clone().with_sample_rate(1.0),
                DeviceError::UnsupportedSetup,
            ),
            (
                good.clone().with_sample_rate(f64::NAN),
                DeviceError::UnsupportedSetup,
            ),
            (
                good.clone().with_buffer_size(7),
                DeviceError::UnsupportedSetup,
            ),
            (
                good.clone().with_inputs(ChannelMask::first(9)),
                DeviceError::UnsupportedSetup,
            ),
            (
                good.clone().with_outputs(ChannelMask::first(7)),
                DeviceError::UnsupportedSetup,
            ),
        ] {
            let result = manager.set_audio_device_setup(mt, &bad, true);
            assert_eq!(result, Err(DevicesError::Device(error)), "{bad:?}");
            assert_eq!(manager.audio_device_setup(mt), before);
            assert_eq!(open_device(&manager, mt).as_deref(), Some("USB"));
        }
    });
}

#[test]
fn b1_close_and_restart() {
    let (lp, backend) = (ManualLoop::new(), backend());
    let mut manager = with_manager(&lp, &[&backend]);
    lp.with_token(|mt| {
        assert_eq!(
            manager.restart_last_audio_device(mt),
            Err(DevicesError::NoDevice)
        );
        let setup = DeviceSetup::new(id("USB")).with_buffer_size(64);
        manager.set_audio_device_setup(mt, &setup, false).unwrap();
        let used = manager.audio_device_setup(mt);
        assert_eq!(manager.restart_last_audio_device(mt), Ok(()));
        assert_eq!(manager.audio_device_setup(mt), used);

        manager.close_audio_device(mt);
        assert!(manager.current_device(mt).is_none());
        manager.restart_last_audio_device(mt).unwrap();
        assert_eq!(manager.audio_device_setup(mt), used);
    });
}

#[test]
fn b1_changing_the_type_opens_its_default_device_syrp_choice() {
    let (lp, first) = (ManualLoop::new(), backend());
    let second = Backend::new(common::SECOND, &[("Other", 0, 2)]);
    let empty = Backend::new("Empty", &[]);
    let mut manager = with_manager(&lp, &[&first, &second, &empty]);
    lp.with_token(|mt| {
        // Nothing is open yet, so this only selects.
        manager.set_current_device_type(mt, "First", false).unwrap();
        assert!(manager.current_device(mt).is_none());
        manager
            .set_audio_device_setup(mt, &DeviceSetup::new(id("USB")), true)
            .unwrap();

        manager.set_current_device_type(mt, "Second", true).unwrap();
        assert_eq!(open_device(&manager, mt).as_deref(), Some("Other"));
        assert_eq!(
            first.driver().run_block(&[], &mut []),
            Err(DeviceError::NotOpen)
        );

        // A device of another type is not found.
        let result = manager.set_audio_device_setup(mt, &DeviceSetup::new(id("USB")), true);
        assert_eq!(result, Err(DevicesError::Device(DeviceError::NotFound)));

        manager.set_current_device_type(mt, "Empty", true).unwrap();
        assert!(manager.current_device(mt).is_none());
        assert_eq!(manager.current_device_type(mt).unwrap().name(), "Empty");
    });
}

#[test]
fn b1_the_chosen_device_is_reopened_when_it_comes_back() {
    let (lp, backend) = (ManualLoop::new(), backend());
    let mut manager = with_manager(&lp, &[&backend]);
    let setup = DeviceSetup::new(id("USB"))
        .with_buffer_size(128)
        .with_outputs(ChannelMask::first(6));
    let (changes, _subscription) = lp.with_token(|mt| {
        manager.set_audio_device_setup(mt, &setup, true).unwrap();
        let changes = Rc::new(Cell::new(0));
        let count = Rc::clone(&changes);
        let subscription = manager.add_change_listener(mt, move |_| count.set(count.get() + 1));
        (changes, subscription)
    });
    lp.run_until_idle().unwrap();
    changes.set(0);
    let used = lp.with_token(|mt| manager.audio_device_setup(mt));

    backend.unplug("USB");
    lp.run_until_idle().unwrap();
    assert_eq!(changes.get(), 1);
    lp.with_token(|mt| {
        assert_eq!(open_device(&manager, mt).as_deref(), Some("Built-in"));
        // Something else in the meantime, which is not the user's choice.
        let other = DeviceSetup::new(id("Built-in"));
        manager.set_audio_device_setup(mt, &other, false).unwrap();
    });
    lp.run_until_idle().unwrap();
    changes.set(0);

    backend.plug("Unrelated", 0, 2);
    lp.run_until_idle().unwrap();
    assert_eq!(changes.get(), 1); // the list of devices changed
    lp.with_token(|mt| assert_eq!(open_device(&manager, mt).as_deref(), Some("Built-in")));

    // Comes back without the channels it had: cannot be opened, and nothing else changes.
    backend.plug("USB", 0, 0);
    lp.run_until_idle().unwrap();
    lp.with_token(|mt| assert_eq!(open_device(&manager, mt).as_deref(), Some("Built-in")));
    backend.unplug("USB");

    backend.plug("USB", 8, 6);
    lp.run_until_idle().unwrap();
    lp.with_token(|mt| {
        assert_eq!(open_device(&manager, mt).as_deref(), Some("USB"));
        assert_eq!(manager.audio_device_setup(mt), used);
    });
}

#[test]
fn b1_unplugging_moves_to_the_default_device_with_the_same_settings() {
    let lp = ManualLoop::new();
    let backend = Backend::new(
        "First",
        &[("Built-in", 1, 2), ("USB", 8, 6), ("Mini", 0, 1)],
    );
    let mut manager = with_manager(&lp, &[&backend]);
    let setup = DeviceSetup::new(id("USB"))
        .with_sample_rate(48_000.0)
        .with_buffer_size(128)
        .with_inputs(ChannelMask::default().with(3))
        .with_outputs(ChannelMask::default().with(1));
    let chosen = lp.with_token(|mt| {
        manager
            .initialise(mt, 1, 2, None, true, None, None)
            .unwrap();
        manager.set_audio_device_setup(mt, &setup, true).unwrap();
        manager.create_state_xml(mt)
    });
    backend.unplug("USB");
    lp.run_until_idle().unwrap();
    // It has the rate, the size and the output, but no fourth input.
    let kept = setup
        .with_device(Some(id("Built-in")))
        .with_inputs(ChannelMask::first(1));
    lp.with_token(|mt| {
        assert_eq!(manager.audio_device_setup(mt), kept);
        assert_eq!(manager.create_state_xml(mt), chosen); // still the user's choice
    });
    // And on to the next, which has no second output, until there is none.
    backend.unplug("Built-in");
    lp.run_until_idle().unwrap();
    let kept = kept
        .with_device(Some(id("Mini")))
        .with_inputs(ChannelMask::default())
        .with_outputs(ChannelMask::first(1));
    lp.with_token(|mt| assert_eq!(manager.audio_device_setup(mt), kept));
    backend.unplug("Mini");
    lp.run_until_idle().unwrap();
    lp.with_token(|mt| assert!(manager.current_device(mt).is_none()));
    backend.plug("USB", 8, 6);
    lp.run_until_idle().unwrap();
    lp.with_token(|mt| assert_eq!(open_device(&manager, mt).as_deref(), Some("USB")));
}

#[test]
fn b1_other_devices_are_not_reopened() {
    let (lp, backend) = (ManualLoop::new(), backend());
    let mut manager = with_manager(&lp, &[&backend]);
    let replug = |closed_by_user: Option<&mut syrp_devices::AudioDeviceManager>| {
        backend.unplug("USB");
        lp.run_until_idle().unwrap();
        if let Some(manager) = closed_by_user {
            lp.with_token(|mt| manager.close_audio_device(mt));
        }
        backend.plug("USB", 8, 6);
        lp.run_until_idle().unwrap();
    };
    // Not chosen by the user.
    lp.with_token(|mt| {
        manager
            .set_audio_device_setup(mt, &DeviceSetup::new(id("USB")), false)
            .unwrap();
    });
    replug(None);
    lp.with_token(|mt| assert_eq!(open_device(&manager, mt).as_deref(), Some("Built-in")));
    // Chosen, but then closed on purpose.
    lp.with_token(|mt| {
        manager
            .set_audio_device_setup(mt, &DeviceSetup::new(id("USB")), true)
            .unwrap();
    });
    replug(Some(&mut manager));
    lp.with_token(|mt| assert!(manager.current_device(mt).is_none()));
}

#[test]
fn b1_a_device_that_went_before_the_news_of_it_still_comes_back() {
    let (lp, backend) = (ManualLoop::new(), backend());
    let mut manager = with_manager(&lp, &[&backend]);
    let setup = DeviceSetup::new(id("USB"));
    lp.with_token(|mt| manager.set_audio_device_setup(mt, &setup, true).unwrap());
    backend.unplug("USB");
    lp.with_token(|mt| {
        let changed = setup.with_buffer_size(64);
        let result = manager.set_audio_device_setup(mt, &changed, true);
        assert_eq!(result, Err(DevicesError::Device(DeviceError::Disconnected)));
        assert!(manager.current_device(mt).is_none());
    });
    lp.run_until_idle().unwrap();
    lp.with_token(|mt| assert_eq!(open_device(&manager, mt).as_deref(), Some("Built-in")));
    backend.plug("USB", 8, 6);
    lp.run_until_idle().unwrap();
    lp.with_token(|mt| assert_eq!(open_device(&manager, mt).as_deref(), Some("USB")));
}

#[test]
fn b1_changes_that_arrive_while_the_device_is_borrowed_are_not_lost() {
    let (lp, backend) = (ManualLoop::new(), backend());
    let mut manager = with_manager(&lp, &[&backend]);
    lp.with_token(|mt| {
        manager
            .set_audio_device_setup(mt, &DeviceSetup::new(id("USB")), true)
            .unwrap();
        let device = manager.current_device(mt).unwrap();
        backend.unplug("USB");
        lp.run_until_idle().unwrap();
        assert_eq!(device.info().name(), "USB");
        drop(device);
        manager.set_current_device_type(mt, "First", false).unwrap(); // any change
        assert_eq!(open_device(&manager, mt).as_deref(), Some("Built-in"));
    });
}

#[test]
fn b1_listeners_hear_of_changes_on_the_message_thread() {
    let (lp, backend) = (ManualLoop::new(), backend());
    let mut manager = with_manager(&lp, &[&backend]);
    let changes = Rc::new(Cell::new(0));
    let count = Rc::clone(&changes);
    let setup = DeviceSetup::new(id("USB"));
    let subscription = lp.with_token(|mt| {
        let subscription = manager.add_change_listener(mt, move |_| count.set(count.get() + 1));
        manager.set_audio_device_setup(mt, &setup, true).unwrap();
        subscription
    });
    assert_eq!(changes.get(), 0);
    lp.run_until_idle().unwrap();
    assert_eq!(changes.get(), 1);
    // The same settings again are no change.
    lp.with_token(|mt| manager.set_audio_device_setup(mt, &setup, true).unwrap());
    lp.run_until_idle().unwrap();
    assert_eq!(changes.get(), 1);
    lp.with_token(|mt| manager.close_audio_device(mt));
    lp.run_until_idle().unwrap();
    assert_eq!(changes.get(), 2);
    drop(subscription);
    lp.with_token(|mt| manager.restart_last_audio_device(mt).unwrap());
    lp.run_until_idle().unwrap();
    assert_eq!(changes.get(), 2);
}

#[test]
fn b1_dropping_the_manager_closes_the_device_and_leaves_the_backend() {
    let (lp, backend) = (ManualLoop::new(), backend());
    let mut manager = with_manager(&lp, &[&backend]);
    lp.with_token(|mt| {
        manager
            .set_audio_device_setup(mt, &DeviceSetup::new(id("USB")), true)
            .unwrap();
    });
    drop(manager);
    assert_eq!(
        backend.driver().run_block(&[], &mut []),
        Err(DeviceError::NotOpen)
    );
    backend.unplug("USB");
    assert_eq!(lp.run_until_idle(), Ok(1)); // the change message sent before the drop
    let _: &dyn AudioDevice = &*backend
        .fake
        .create_fake(&id("Built-in"))
        .map(Box::new)
        .unwrap();
}
