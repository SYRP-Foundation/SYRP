// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B4: saving and restoring a `KnownPluginList`.

use proptest::prelude::*;
use syrp_plugin_list::{Diagnostic, KnownPluginList, PluginDescription, PluginListError};
use syrp_sys::Time;
use syrp_var::{TextFormat, XmlDocument, XmlElement};

fn small() -> KnownPluginList {
    let list = KnownPluginList::new();
    list.add_type(
        PluginDescription::new("Gain", "VST3", "/p/gain.vst3")
            .with_uid(1)
            .with_manufacturer("Acme")
            .with_last_info_update_time(Time::from_millis(5)),
    );
    list.add_type(
        PluginDescription::new("Synth & Co", "CLAP", "com.acme.synth")
            .with_uid(2)
            .with_instrument(true),
    );
    list.add_to_blacklist("/p/crashes.vst3");
    list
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
fn b4_create_xml_matches_golden() {
    let golden = include_str!("golden/known_list.xml")
        .lines()
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(text(&small().create_xml()), golden);
}

#[test]
fn b4_round_trip_through_text() {
    let parsed = XmlDocument::new(&text(&small().create_xml()))
        .document_element()
        .unwrap();
    let copy = KnownPluginList::new();
    assert!(copy.recreate_from_xml(&parsed).unwrap());
    assert_eq!(copy, small());
}

#[test]
fn b4_recreate_replaces_both_types_and_blacklist() {
    let list = KnownPluginList::new();
    list.add_type(PluginDescription::new("Old", "VST3", "old"));
    list.add_to_blacklist("old-bad");
    assert!(list.recreate_from_xml(&small().create_xml()).unwrap());
    assert_eq!(list, small());
    // Loading the same document again changes nothing.
    assert!(!list.recreate_from_xml(&small().create_xml()).unwrap());
}

#[test]
fn b4_wrong_root_is_a_coded_error_and_leaves_the_list_unchanged() {
    let list = small();
    let err = list
        .recreate_from_xml(&XmlElement::new("OTHER").unwrap())
        .unwrap_err();
    assert_eq!(err.code().as_str(), "SYRP-PLUGIN-0103");
    assert!(
        matches!(&err, PluginListError::UnexpectedElement { expected: "KNOWNPLUGINS", found, .. } if found == "OTHER")
    );
    assert_eq!(list, small());
}

#[test]
fn b4_a_bad_plugin_child_leaves_the_list_unchanged() {
    let mut xml = small().create_xml();
    xml.add_child_element(XmlElement::new("PLUGIN").unwrap()); // no name, format or file
    let list = KnownPluginList::new();
    list.add_type(PluginDescription::new("Keep", "VST3", "keep"));
    let err = list.recreate_from_xml(&xml).unwrap_err();
    assert_eq!(err.code().as_str(), "SYRP-PLUGIN-0101");
    assert_eq!(list.num_types(), 1);
}

#[test]
fn b4_unknown_children_ignored_and_repeated_blacklist_entries_kept_once() {
    let mut xml = small().create_xml();
    xml.add_child_element(XmlElement::new("FUTURE").unwrap());
    let mut again = XmlElement::new("BLACKLISTED").unwrap();
    again.set_attribute("file", "/p/crashes.vst3").unwrap();
    xml.add_child_element(again);
    let list = KnownPluginList::new();
    list.recreate_from_xml(&xml).unwrap();
    assert_eq!(list, small());
}

#[test]
fn b4_recreate_fires_the_change_callback_once() {
    let list = KnownPluginList::new();
    let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = std::sync::Arc::clone(&count);
    list.on_change(Box::new(move || {
        seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }));
    list.recreate_from_xml(&small().create_xml()).unwrap();
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
}

fn description() -> impl Strategy<Value = PluginDescription> {
    (
        (
            "[ -~]{0,8}",
            "[A-Za-z0-9]{1,5}",
            "[ -~]{0,12}",
            "[ -~]{0,6}",
            "[ -~]{0,6}",
        ),
        (
            any::<u32>(),
            any::<u32>(),
            any::<bool>(),
            (0u32..64, 0u32..64),
            any::<i64>(),
        ),
    )
        .prop_map(
            |((name, format, file, category, maker), (uid, old, instrument, (i, o), time))| {
                PluginDescription::new(name, format, file)
                    .with_category(category)
                    .with_manufacturer(maker)
                    .with_uid(uid)
                    .with_deprecated_uid(old)
                    .with_instrument(instrument)
                    .with_channels(i, o)
                    .with_last_info_update_time(Time::from_millis(time))
            },
        )
}

proptest! {
    #[test]
    fn b4_recreate_from_xml_of_create_xml_is_equal(
        descriptions in proptest::collection::vec(description(), 0..12),
        blacklist in proptest::collection::vec("[ -~]{0,10}", 0..6),
    ) {
        let list = KnownPluginList::new();
        for d in descriptions {
            list.add_type(d);
        }
        for f in &blacklist {
            list.add_to_blacklist(f);
        }
        let copy = KnownPluginList::new();
        copy.recreate_from_xml(&list.create_xml()).unwrap();
        prop_assert_eq!(&copy, &list);
        // And through text.
        let parsed = XmlDocument::new(&text(&list.create_xml())).document_element().unwrap();
        let from_text = KnownPluginList::new();
        from_text.recreate_from_xml(&parsed).unwrap();
        prop_assert_eq!(&from_text, &list);
    }
}
