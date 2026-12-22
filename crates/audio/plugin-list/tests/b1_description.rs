// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1: `PluginDescription`, its identifier string, duplicate rule and descriptor conversion.

use syrp_plugin_api::{PluginCategory, PluginDescriptor, PluginFormat};
use syrp_plugin_list::{Diagnostic, PluginDescription, PluginListError};
use syrp_sys::Time;

fn gain() -> PluginDescription {
    PluginDescription::new("Gain", "VST3", "/plugins/gain.vst3").with_uid(0x1234)
}

#[test]
fn b1_new_starts_empty_and_builders_set_every_field() {
    let d = PluginDescription::new("A", "VST3", "f");
    assert_eq!(
        (
            d.descriptive_name(),
            d.category(),
            d.manufacturer(),
            d.version()
        ),
        ("", "", "", "")
    );
    assert_eq!(
        (d.uid(), d.deprecated_uid(), d.num_input_channels()),
        (0, 0, 0)
    );
    assert!(!d.is_instrument() && !d.has_shared_container() && !d.has_ara_extension());
    let d = d
        .with_descriptive_name("Alpha")
        .with_category("Dynamics")
        .with_manufacturer("M")
        .with_version("2.0")
        .with_channels(1, 2)
        .with_instrument(true)
        .with_shared_container(true)
        .with_ara_extension(true)
        .with_deprecated_uid(5)
        .with_last_file_modification_time(Time::from_millis(10))
        .with_last_info_update_time(Time::from_millis(20));
    assert_eq!(
        (
            d.descriptive_name(),
            d.category(),
            d.manufacturer(),
            d.version()
        ),
        ("Alpha", "Dynamics", "M", "2.0")
    );
    assert_eq!(
        (
            d.num_input_channels(),
            d.num_output_channels(),
            d.deprecated_uid()
        ),
        (1, 2, 5)
    );
    assert!(d.is_instrument() && d.has_shared_container() && d.has_ara_extension());
    assert_eq!(
        (
            d.last_file_modification_time().to_millis(),
            d.last_info_update_time().to_millis()
        ),
        (10, 20)
    );
}

/// Syrp's choice: the identifier is `format-name-filehash-uid`, the hash FNV-1a over the file text.
#[test]
fn b1_identifier_string_syrp_choice() {
    // FNV-1a("") is the offset basis; FNV-1a("a") is a published test vector.
    let empty = PluginDescription::new("x", "CLAP", "");
    assert_eq!(empty.identifier_string(), "CLAP-x-811c9dc5-00000000");
    let a = PluginDescription::new("My Gain!", "VST3", "a").with_uid(0xabc);
    assert_eq!(a.identifier_string(), "VST3-My_Gain_-e40c292c-00000abc");
}

#[test]
fn b1_matches_identifier_string_compares_whole_string() {
    let d = gain();
    assert!(d.matches_identifier_string(&d.identifier_string()));
    assert!(!d.matches_identifier_string(&d.clone().with_uid(1).identifier_string()));
    assert!(
        !d.matches_identifier_string(
            &d.clone()
                .with_file_or_identifier("/other")
                .identifier_string()
        )
    );
    assert!(!d.matches_identifier_string(""));
}

#[test]
fn b1_is_duplicate_of_needs_same_format_file_and_uid() {
    let d = gain();
    assert!(d.is_duplicate_of(&d.clone().with_name("Renamed").with_version("9")));
    assert!(!d.is_duplicate_of(&d.clone().with_format_name("CLAP")));
    assert!(!d.is_duplicate_of(&d.clone().with_file_or_identifier("/plugins/other.vst3")));
    assert!(!d.is_duplicate_of(&d.clone().with_uid(0x9999)));
}

#[test]
fn b1_is_duplicate_of_follows_deprecated_uid_both_ways() {
    let old = gain();
    let new = gain().with_uid(2).with_deprecated_uid(0x1234);
    assert!(new.is_duplicate_of(&old));
    assert!(old.is_duplicate_of(&new));
    // Two zero deprecated ids never match each other.
    assert!(!gain().with_uid(1).is_duplicate_of(&gain().with_uid(2)));
    // Both deprecated to the same old id.
    let a = gain().with_uid(3).with_deprecated_uid(7);
    let b = gain().with_uid(4).with_deprecated_uid(7);
    assert!(a.is_duplicate_of(&b));
}

#[test]
fn b1_from_descriptor_carries_overlapping_fields() {
    let d = PluginDescriptor::new("Synth", "Example", (1, 2, 3))
        .with_id(PluginFormat::Clap, "com.example.synth")
        .with_id(PluginFormat::Vst3, "0123456789abcdef0123456789abcdef")
        .with_category(PluginCategory::Instrument)
        .with_category(PluginCategory::Effect);
    let clap = PluginDescription::from_descriptor(&d, PluginFormat::Clap).unwrap();
    assert_eq!(clap.name(), "Synth");
    assert_eq!(clap.manufacturer(), "Example");
    assert_eq!(clap.version(), "1.2.3");
    assert_eq!(clap.format_name(), "CLAP");
    assert_eq!(clap.file_or_identifier(), "com.example.synth");
    assert_eq!(clap.category(), "Instrument");
    assert!(clap.is_instrument());
    let vst3 = PluginDescription::from_descriptor(&d, PluginFormat::Vst3).unwrap();
    assert_eq!(vst3.format_name(), "VST3");
    assert!(!vst3.is_duplicate_of(&clap));
}

#[test]
fn b1_from_descriptor_without_an_id_for_the_format_is_a_coded_error() {
    let d = PluginDescriptor::new("Synth", "Example", (1, 0, 0)).with_id(PluginFormat::Clap, "a.b");
    let err = PluginDescription::from_descriptor(&d, PluginFormat::Lv2).unwrap_err();
    assert!(matches!(
        &err,
        PluginListError::NoIdForFormat { format: "LV2", .. }
    ));
    assert_eq!(err.code().as_str(), "SYRP-PLUGIN-0103");
    assert!(err.to_string().starts_with("SYRP-PLUGIN-0103"));
}

#[test]
fn b1_format_names_cover_every_contract_format() {
    let names = [
        PluginFormat::Clap,
        PluginFormat::Vst3,
        PluginFormat::AudioUnit,
        PluginFormat::Lv2,
        PluginFormat::Aax,
    ]
    .map(PluginDescription::format_name_of);
    assert_eq!(names, ["CLAP", "VST3", "AudioUnit", "LV2", "AAX"]);
}
