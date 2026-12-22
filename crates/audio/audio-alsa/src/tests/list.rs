// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2: the device list and ids.

use syrp_device_api::DeviceId;

use super::mock::{Mock, Sim, card, hint};
use crate::list;
use crate::pcm::card_of;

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
    let devices = list::devices(&desktop()).unwrap();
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
    let devices = list::devices(&desktop()).unwrap();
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
    assert_eq!(list::default_device(&mock), Ok(Some(id("default"))));
    mock.world().hints.clear();
    assert_eq!(
        list::default_device(&mock),
        Ok(Some(id("hw:CARD=PCH,DEV=0")))
    );
    mock.world().cards.truncate(1);
    assert_eq!(
        list::default_device(&mock),
        Ok(Some(id("hw:CARD=Webcam,DEV=0")))
    );
    mock.world().cards.clear();
    assert_eq!(list::default_device(&mock), Ok(None));
}
