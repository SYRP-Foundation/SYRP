// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2: the XML form of a description, pinned by a golden file.

use syrp_plugin_list::{Diagnostic, PluginDescription, PluginListError};
use syrp_sys::Time;
use syrp_var::{TextFormat, XmlDocument, XmlElement};

fn full() -> PluginDescription {
    PluginDescription::new("Big Synth & <Co>", "VST3", "/plugins/Big Synth.vst3")
        .with_descriptive_name("Big Synth (8 voices)")
        .with_category("Synth|Pad")
        .with_manufacturer("Example \"Audio\"")
        .with_version("2.1.0")
        .with_last_file_modification_time(Time::from_millis(1_700_000_000_123))
        .with_last_info_update_time(Time::from_millis(1_700_000_005_456))
        .with_uid(0xdead_beef)
        .with_deprecated_uid(0x1234)
        .with_instrument(true)
        .with_channels(0, 2)
        .with_shared_container(true)
        .with_ara_extension(true)
}

fn text(xml: &XmlElement) -> String {
    let format = TextFormat::new()
        .with_new_line_chars("\n")
        .with_line_wrap(0);
    xml.to_string(&format)
        .lines()
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn b2_to_xml_matches_golden() {
    let golden = include_str!("golden/description.xml")
        .lines()
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(text(&full().to_xml()), golden);
}

#[test]
fn b2_round_trip_in_memory_and_through_text() {
    let d = full();
    assert_eq!(PluginDescription::from_xml(&d.to_xml()).unwrap(), d);
    let parsed = XmlDocument::new(&text(&d.to_xml()))
        .document_element()
        .unwrap();
    assert_eq!(PluginDescription::from_xml(&parsed).unwrap(), d);
    let empty = PluginDescription::default()
        .with_file_or_identifier("f")
        .with_name("n")
        .with_format_name("CLAP");
    assert_eq!(PluginDescription::from_xml(&empty.to_xml()).unwrap(), empty);
}

#[test]
fn b2_times_round_trip_to_the_millisecond_including_negative() {
    for ms in [0, 1, 999, 1_700_000_000_123, -1, i64::MAX / 2, i64::MIN / 2] {
        let d = PluginDescription::new("n", "VST3", "f")
            .with_last_file_modification_time(Time::from_millis(ms))
            .with_last_info_update_time(Time::from_millis(ms));
        let back = PluginDescription::from_xml(&d.to_xml()).unwrap();
        assert_eq!(back.last_file_modification_time().to_millis(), ms);
        assert_eq!(back.last_info_update_time().to_millis(), ms);
    }
}

#[test]
fn b2_missing_required_attribute_is_coded() {
    for missing in ["name", "format", "file"] {
        let mut xml = full().to_xml();
        assert!(xml.remove_attribute(missing));
        let err = PluginDescription::from_xml(&xml).unwrap_err();
        assert_eq!(err.code().as_str(), "SYRP-PLUGIN-0101");
        assert!(
            matches!(err, PluginListError::MissingAttribute { attribute, .. } if attribute == missing)
        );
    }
}

#[test]
fn b2_optional_attributes_default_when_absent() {
    let mut xml = XmlElement::new("PLUGIN").unwrap();
    for (k, v) in [("name", "n"), ("format", "CLAP"), ("file", "f")] {
        xml.set_attribute(k, v).unwrap();
    }
    let d = PluginDescription::from_xml(&xml).unwrap();
    assert_eq!(d, PluginDescription::new("n", "CLAP", "f"));
}

#[test]
fn b2_unknown_attributes_are_ignored() {
    let mut xml = full().to_xml();
    xml.set_attribute("addedLater", "whatever").unwrap();
    assert_eq!(PluginDescription::from_xml(&xml).unwrap(), full());
}

#[test]
fn b2_invalid_values_are_coded() {
    for (attribute, value) in [
        ("uid", "xyz"),
        ("uid", "123456789"),
        ("uid", "+ff"),
        ("uid", "000000001"),
        ("numInputs", "+5"),
        ("deprecatedUid", ""),
        ("numInputs", "-1"),
        ("numOutputs", "two"),
        ("isInstrument", "yes"),
        ("isShell", "2"),
        ("hasARA", "true"),
        ("fileTime", "1.5"),
        ("infoTime", "now"),
    ] {
        let mut xml = full().to_xml();
        xml.set_attribute(attribute, value).unwrap();
        let err = PluginDescription::from_xml(&xml).unwrap_err();
        assert_eq!(
            err.code().as_str(),
            "SYRP-PLUGIN-0102",
            "{attribute}={value}"
        );
        assert!(
            matches!(&err, PluginListError::InvalidAttribute { attribute: a, value: v, .. } if *a == attribute && v == value)
        );
    }
}

#[test]
fn b2_wrong_tag_is_coded() {
    let xml = XmlElement::new("OTHER").unwrap();
    let err = PluginDescription::from_xml(&xml).unwrap_err();
    assert!(
        matches!(&err, PluginListError::UnexpectedElement { expected: "PLUGIN", found, .. } if found == "OTHER")
    );
    assert_eq!(err.code().as_str(), "SYRP-PLUGIN-0103");
}
