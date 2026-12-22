// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B5: saving and restoring the settings.

mod common;

use common::{Backend, id, open_device, with_manager};
use syrp_device_api::fake::FakeMidiDeviceType;
use syrp_device_api::{ChannelMask, DeviceError, DeviceId};
use syrp_devices::{AudioDeviceManager, DeviceSetup, DevicesError};
use syrp_error::Diagnostic;
use syrp_loop_api::{ManualLoop, MessageThread};
use syrp_var::{TextFormat, XmlDocument, XmlElement};

const DEVICES: &[(&str, u32, u32)] = &[("Built-in", 2, 2), ("USB", 8, 8)];

fn usb() -> DeviceSetup {
    DeviceSetup::new(id("USB"))
        .with_sample_rate(96_000.0)
        .with_buffer_size(64)
        .with_inputs(ChannelMask::first(0).with(2).with(3))
        .with_outputs(ChannelMask::first(2))
}

fn midi() -> Box<FakeMidiDeviceType> {
    Box::new(FakeMidiDeviceType::new(&["Keys", "Pads"], &["Synth"]))
}

fn midi_ids(manager: &AudioDeviceManager, mt: &MessageThread<'_>) -> [DeviceId; 3] {
    let types = manager.midi_device_types(mt);
    let (inputs, outputs) = (types[0].inputs(), types[0].outputs());
    [&inputs[0], &inputs[1], &outputs[0]].map(|port| port.id().clone())
}

/// Writes the XML to text and reads it again, as an app does.
fn through_text(xml: &XmlElement) -> XmlElement {
    XmlDocument::parse(&xml.to_string(&TextFormat::default())).unwrap()
}

fn parse(xml: &str) -> XmlElement {
    XmlDocument::parse(xml).unwrap()
}

/// Settings for the USB device, saved by an earlier run.
fn saved_usb() -> XmlElement {
    let (lp, backend) = (ManualLoop::new(), Backend::new("Fake", DEVICES));
    let mut manager = with_manager(&lp, &[&backend]);
    lp.with_token(|mt| {
        manager.set_audio_device_setup(mt, &usb(), true).unwrap();
        manager.create_state_xml(mt).unwrap()
    })
}

#[test]
fn b5_the_settings_survive_a_round_trip() {
    let saved = {
        let lp = ManualLoop::new();
        let backends = ["First", "Second"].map(|name| Backend::new(name, DEVICES));
        let mut manager = with_manager(&lp, &backends.each_ref());
        lp.with_token(|mt| {
            manager.add_midi_device_type(mt, midi());
            let [keys, _, synth] = midi_ids(&manager, mt);
            manager.set_current_device_type(mt, "Second", true).unwrap();
            manager.set_audio_device_setup(mt, &usb(), true).unwrap();
            manager
                .set_midi_input_device_enabled(mt, &keys, true)
                .unwrap();
            manager
                .set_default_midi_output_device(mt, Some(&synth))
                .unwrap();
            through_text(&manager.create_state_xml(mt).unwrap())
        })
    };

    let lp = ManualLoop::new();
    let backends = ["First", "Second"].map(|name| Backend::new(name, DEVICES));
    let mut manager = with_manager(&lp, &backends.each_ref());
    lp.with_token(|mt| {
        manager.add_midi_device_type(mt, midi());
        let [keys, pads, synth] = midi_ids(&manager, mt);
        // Not part of the saved state, so it goes.
        manager
            .set_midi_input_device_enabled(mt, &pads, true)
            .unwrap();
        manager
            .initialise(mt, 2, 2, Some(&saved), false, None, None)
            .unwrap();
        assert_eq!(manager.current_device_type(mt).unwrap().name(), "Second");
        assert_eq!(open_device(&manager, mt).as_deref(), Some("USB"));
        assert_eq!(manager.audio_device_setup(mt), usb());
        assert!(manager.is_midi_input_device_enabled(mt, &keys));
        assert!(!manager.is_midi_input_device_enabled(mt, &pads));
        assert_eq!(manager.default_midi_output_id(mt), Some(synth));
        assert!(manager.default_midi_output(mt).is_some());
        assert_eq!(manager.create_state_xml(mt), Some(saved));
    });
}

#[test]
fn b5_the_xml_has_this_form_syrp_choice() {
    let expected = r#"<AudioDevices type="Fake" device="fake:USB" name="USB" sampleRate="96000"
        bufferSize="64" inputs="0011" outputs="11"/>"#;
    assert_eq!(saved_usb(), parse(expected));

    let (lp, backend) = (ManualLoop::new(), Backend::new("Fake", DEVICES));
    let mut manager = with_manager(&lp, &[&backend]);
    lp.with_token(|mt| {
        let port = DeviceId::new("a<b");
        // A missing port is an error, but stays selected.
        assert!(
            manager
                .set_midi_input_device_enabled(mt, &port, true)
                .is_err()
        );
        assert!(
            manager
                .set_default_midi_output_device(mt, Some(&port))
                .is_err()
        );
        let expected = r#"<AudioDevices><MidiInput device="a&lt;b"/><MidiOutput device="a&lt;b"/>
            </AudioDevices>"#;
        let saved = through_text(&manager.create_state_xml(mt).unwrap());
        assert!(saved.is_equivalent_to(&parse(expected), false));
    });
}

#[test]
fn b5_only_what_the_user_chose_is_saved() {
    let (lp, backend) = (ManualLoop::new(), Backend::new("Fake", DEVICES));
    let mut manager = with_manager(&lp, &[&backend]);
    lp.with_token(|mt| {
        assert_eq!(manager.create_state_xml(mt), None);
        manager
            .initialise(mt, 2, 2, None, true, None, None)
            .unwrap();
        manager.set_audio_device_setup(mt, &usb(), false).unwrap();
        assert_eq!(manager.create_state_xml(mt), None);

        manager.set_audio_device_setup(mt, &usb(), true).unwrap();
        let other = DeviceSetup::new(id("Built-in"));
        manager.set_audio_device_setup(mt, &other, false).unwrap();
        assert_eq!(manager.create_state_xml(mt), Some(saved_usb()));

        // Choosing no device is a choice too.
        manager
            .set_audio_device_setup(mt, &DeviceSetup::default(), true)
            .unwrap();
        let saved = manager.create_state_xml(mt).unwrap();
        manager
            .initialise(mt, 2, 2, None, true, None, None)
            .unwrap();
        manager
            .initialise(mt, 2, 2, Some(&saved), true, None, None)
            .unwrap();
        assert!(manager.current_device(mt).is_none());
        assert_eq!(manager.create_state_xml(mt), Some(saved));
    });
}

#[test]
fn b5_a_missing_device_falls_back_to_the_default_and_is_opened_when_it_comes() {
    let saved = saved_usb();
    let (lp, backend) = (ManualLoop::new(), Backend::new("Fake", &DEVICES[..1]));
    let mut manager = with_manager(&lp, &[&backend]);
    lp.with_token(|mt| {
        let result = manager.initialise(mt, 2, 2, Some(&saved), false, None, None);
        assert_eq!(result, Err(DevicesError::Device(DeviceError::NotFound)));
        assert!(manager.current_device(mt).is_none());

        manager
            .initialise(mt, 2, 2, Some(&saved), true, None, None)
            .unwrap();
        assert_eq!(open_device(&manager, mt).as_deref(), Some("Built-in"));
        // Saving now does not forget the missing device.
        assert_eq!(manager.create_state_xml(mt).as_ref(), Some(&saved));
    });
    backend.plug("USB", 8, 8);
    lp.run_until_idle().unwrap();
    lp.with_token(|mt| assert_eq!(manager.audio_device_setup(mt), usb()));
}

#[test]
fn b5_the_fallback_uses_the_preferred_setup_or_name() {
    let saved = saved_usb();
    let devices = [("Built-in", 2, 2), ("Other", 2, 2)];
    let (lp, backend) = (ManualLoop::new(), Backend::new("Fake", &devices));
    let mut manager = with_manager(&lp, &[&backend]);
    lp.with_token(|mt| {
        manager
            .initialise(mt, 2, 2, Some(&saved), true, Some("oth*"), None)
            .unwrap();
        assert_eq!(open_device(&manager, mt).as_deref(), Some("Other"));
        let setup = DeviceSetup::default().with_buffer_size(64);
        manager
            .initialise(mt, 2, 2, Some(&saved), true, None, Some(&setup))
            .unwrap();
        assert_eq!(open_device(&manager, mt).as_deref(), Some("Built-in"));
        assert_eq!(manager.audio_device_setup(mt).buffer_size(), 64);

        // A state without audio settings leaves them to the other arguments.
        let midi_only = parse("<AudioDevices/>");
        manager
            .initialise(mt, 2, 2, Some(&midi_only), false, Some("oth*"), None)
            .unwrap();
        assert_eq!(open_device(&manager, mt).as_deref(), Some("Other"));
    });
}

#[test]
fn b5_a_type_that_is_not_registered() {
    let saved = saved_usb();
    let (lp, backend) = (ManualLoop::new(), Backend::new("Other", DEVICES));
    let mut manager = with_manager(&lp, &[&backend]);
    lp.with_token(|mt| {
        let result = manager.initialise(mt, 2, 2, Some(&saved), false, None, None);
        assert_eq!(result.unwrap_err().code().as_str(), "SYRP-DEVICE-0600");
        manager
            .initialise(mt, 2, 2, Some(&saved), true, None, None)
            .unwrap();
        assert_eq!(open_device(&manager, mt).as_deref(), Some("Built-in"));
        assert_eq!(manager.create_state_xml(mt), Some(saved));
    });
}

#[test]
fn b5_a_device_whose_id_changed_is_found_by_name_syrp_choice() {
    let (lp, backend) = (ManualLoop::new(), Backend::new("Fake", DEVICES));
    let mut manager = with_manager(&lp, &[&backend]);
    lp.with_token(|mt| {
        let saved = parse(r#"<AudioDevices type="Fake" device="old" name="USB"/>"#);
        manager
            .initialise(mt, 2, 2, Some(&saved), false, None, None)
            .unwrap();
        assert_eq!(open_device(&manager, mt).as_deref(), Some("USB"));

        // The id counts first.
        let saved = parse(r#"<AudioDevices type="Fake" device="fake:Built-in" name="USB"/>"#);
        manager
            .initialise(mt, 2, 2, Some(&saved), false, None, None)
            .unwrap();
        assert_eq!(open_device(&manager, mt).as_deref(), Some("Built-in"));
    });
}

#[test]
fn b5_saved_midi_ports_open_when_they_appear() {
    let (lp, backend) = (ManualLoop::new(), Backend::new("Fake", DEVICES));
    let mut manager = with_manager(&lp, &[&backend]);
    lp.with_token(|mt| {
        let [keys, _, synth] = {
            let mut other = AudioDeviceManager::new(mt, syrp_loop_api::MessageLoop::task_sender(&lp));
            other.add_midi_device_type(mt, midi());
            midi_ids(&other, mt)
        };
        let saved = parse(&format!(
            r#"<AudioDevices><MidiInput device="{keys}"/><MidiOutput device="{synth}"/></AudioDevices>"#
        ));
        manager
            .initialise(mt, 2, 2, Some(&saved), false, None, None)
            .unwrap();
        assert!(!manager.is_midi_input_device_enabled(mt, &keys));
        manager.add_midi_device_type(mt, midi());
        assert!(manager.is_midi_input_device_enabled(mt, &keys));
        assert!(manager.default_midi_output(mt).is_some());
    });
}

#[test]
fn b5_malformed_state_is_refused_or_replaced_by_the_default() {
    let (lp, backend) = (ManualLoop::new(), Backend::new("Fake", DEVICES));
    let mut manager = with_manager(&lp, &[&backend]);
    let many = "1".repeat(ChannelMask::MAX_CHANNELS as usize + 1);
    lp.with_token(|mt| {
        for xml in [
            "<SomethingElse/>",
            r#"<AudioDevices type="Fake" device="fake:USB" sampleRate="fast"/>"#,
            r#"<AudioDevices type="Fake" device="fake:USB" sampleRate="NaN"/>"#,
            r#"<AudioDevices type="Fake" device="fake:USB" sampleRate="-1"/>"#,
            r#"<AudioDevices type="Fake" device="fake:USB" bufferSize="1.5"/>"#,
            r#"<AudioDevices type="Fake" device="fake:USB" inputs="012"/>"#,
            &format!(r#"<AudioDevices type="Fake" device="fake:USB" outputs="{many}"/>"#),
            "<AudioDevices><MidiInput/></AudioDevices>",
        ] {
            let xml = parse(xml);
            let result = manager.initialise(mt, 2, 2, Some(&xml), false, None, None);
            assert_eq!(result.unwrap_err().code().as_str(), "SYRP-DEVICE-0603");
            assert!(manager.current_device(mt).is_none());
            manager
                .initialise(mt, 2, 2, Some(&xml), true, None, None)
                .unwrap();
            assert_eq!(open_device(&manager, mt).as_deref(), Some("Built-in"));
            assert_eq!(manager.create_state_xml(mt), None);
        }
    });
}
