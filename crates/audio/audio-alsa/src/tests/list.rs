// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2: the device list, ids and creation.

use syrp_device_api::{DeviceError, DeviceId};

use super::mock::{Mock, Sim, card, hint};
use crate::AlsaError;
use crate::device_type::DeviceType;
use crate::pcm::{Errno, card_of};

fn desktop() -> Mock {
    let mock = Mock::new(Some(Sim::default()), Some(Sim::default()));
    let mut world = mock.world();
    world.cards = vec![
        card("Webcam", 0, false),
        card("PCH", 0, true),
        card("PCH", 3, true),
    ];
    world.hints = vec![
        hint("null", "Discard all samples"),
        hint("default", "Default Audio Device\nsecond line"),
        hint("pipewire", ""),
        hint("front:CARD=PCH,DEV=0", "HDA Intel PCH"),
        hint("hw:CARD=PCH,DEV=0", "HDA Intel PCH"),
    ];
    drop(world);
    mock
}

fn id(text: &str) -> DeviceId {
    DeviceId::new(text)
}

#[test]
fn b2_lists_card_devices_by_persistent_id() {
    let devices = DeviceType::new(desktop()).devices().unwrap();
    let ids: Vec<&str> = devices.iter().map(|d| d.id().as_str()).collect();
    assert_eq!(
        ids[..3],
        [
            "hw:CARD=Webcam,DEV=0",
            "hw:CARD=PCH,DEV=0",
            "hw:CARD=PCH,DEV=3"
        ]
    );
    assert_eq!(devices[1].name(), "PCH card, Analog");
    assert_eq!(card_of(devices[1].id()), Some("PCH"));
    assert_eq!(card_of(&id("default")), None);
}

#[test]
fn b2_lists_system_wide_plugins_but_not_per_card_ones_syrp_choice() {
    let devices = DeviceType::new(desktop()).devices().unwrap();
    let plugins: Vec<(&str, &str)> = devices[3..]
        .iter()
        .map(|d| (d.id().as_str(), d.name()))
        .collect();
    let expected = [
        ("default", "Default Audio Device (default)"),
        ("pipewire", "pipewire"),
    ];
    assert_eq!(plugins, expected);
}

#[test]
fn b2_default_device_is_default_then_the_first_that_plays_syrp_choice() {
    let mock = desktop();
    let ty = DeviceType::new(mock.clone());
    assert_eq!(ty.default_device(), Ok(Some(id("default"))));
    mock.world().hints.clear();
    assert_eq!(ty.default_device(), Ok(Some(id("hw:CARD=PCH,DEV=0"))));
    mock.world().cards.truncate(1);
    assert_eq!(ty.default_device(), Ok(Some(id("hw:CARD=Webcam,DEV=0"))));
    mock.world().cards.clear();
    assert_eq!(ty.default_device(), Ok(None));
}

#[test]
fn b2_create_probes_both_directions_and_names_channels() {
    let mock = desktop();
    mock.world().capture.as_mut().unwrap().caps.channels = (1, 1);
    let device = DeviceType::new(mock.clone())
        .create(&id("hw:CARD=PCH,DEV=0"))
        .unwrap();
    assert_eq!(device.info().name(), "PCH card, Analog");
    assert_eq!(device.input_channel_names(), ["Input 1"]);
    assert_eq!(device.output_channel_names(), ["Output 1", "Output 2"]);
    assert_eq!(device.available_buffer_sizes().first(), Some(&16));
    assert!(device.available_sample_rates().contains(&48_000.0));
    let opened = ["Capture hw:CARD=PCH,DEV=0", "Playback hw:CARD=PCH,DEV=0"];
    assert_eq!(mock.world().opened, opened);
}

#[test]
fn b2_unknown_ids_are_not_found_and_missing_directions_have_no_channels() {
    let mock = desktop();
    let ty = DeviceType::new(mock.clone());
    let missing = AlsaError::Device(DeviceError::NotFound);
    assert_eq!(ty.create(&id("hw:CARD=Gone,DEV=0")).err(), Some(missing));
    let half = ty.create_duplex(&id("default"), &id("hw:CARD=Gone,DEV=0"));
    assert_eq!(half.err(), Some(missing));
    mock.world().capture = None;
    let device = ty.create(&id("default")).unwrap();
    assert!(device.input_channel_names().is_empty());
    assert_eq!(device.last_error(), None);
}

#[test]
fn b2_a_busy_device_is_created_and_reports_busy() {
    let mock = desktop();
    mock.world().open_error = Some(Errno::BUSY);
    let device = DeviceType::new(mock).create(&id("default")).unwrap();
    assert!(device.output_channel_names().is_empty());
    assert_eq!(device.last_error(), Some(AlsaError::Busy { errno: -16 }));
}
