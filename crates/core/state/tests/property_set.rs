//! WP-1.2-06 B1: `PropertySet`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};

use syrp_state::{Diagnostic, PropertySet, StateErrorKind};
use syrp_var::{XmlDocument, XmlElement};

fn pairs(set: &PropertySet) -> Vec<(String, String)> {
    set.all_properties()
}

fn owned(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    let own = |(k, v): &(&str, &str)| ((*k).to_owned(), (*v).to_owned());
    expected.iter().map(own).collect()
}

/// A callback that counts its calls.
fn count_changes(set: &PropertySet) -> Arc<AtomicUsize> {
    let count = Arc::new(AtomicUsize::new(0));
    let c = count.clone();
    set.set_change_callback(move |_| {
        c.fetch_add(1, Ordering::SeqCst);
    });
    count
}

#[test]
fn b1_is_send_and_sync() {
    fn check<T: Send + Sync>() {}
    check::<PropertySet>();
}

#[test]
fn b1_keeps_insertion_order_when_values_change() {
    let set = PropertySet::new(false);
    for key in ["c", "a", "b", "d"] {
        assert!(set.set_value(key, key));
    }
    assert!(set.set_value("a", "new"));
    assert!(set.remove_value("c"));
    assert!(!set.remove_value("c"));
    assert_eq!(pairs(&set), owned(&[("a", "new"), ("b", "b"), ("d", "d")]));
    assert_eq!(set.value("d").as_deref(), Some("d"));
    set.set_value("c", "last");
    assert_eq!(pairs(&set).last().unwrap().0, "c");
}

#[test]
fn b1_typed_values_follow_the_var_table() {
    let set = PropertySet::new(false);
    set.set_value("i", i32::MIN);
    set.set_value("l", i64::MAX);
    set.set_value("d", 0.1);
    set.set_value("t", true);
    set.set_value("f", false);
    set.set_value("text", " 12.5px");
    set.set_value("word", "yes");
    assert_eq!(set.int_value("i", 0), i32::MIN);
    assert_eq!(set.value("l").unwrap(), i64::MAX.to_string());
    assert_eq!(set.int_value("l", 0), i32::MAX);
    assert_eq!(set.double_value("d", 0.0), 0.1);
    assert!(set.bool_value("t", false));
    assert!(!set.bool_value("f", true));
    assert_eq!(set.int_value("text", 0), 12);
    assert_eq!(set.double_value("text", 0.0), 12.5);
    assert!(set.bool_value("text", false));
    // Present but not a number: zero, not the default.
    assert_eq!(set.int_value("word", 7), 0);
    assert_eq!(set.double_value("word", 7.0), 0.0);
    assert!(!set.bool_value("word", true));
}

#[test]
fn b1_missing_keys_give_the_default() {
    let set = PropertySet::new(false);
    assert_eq!(set.value("x"), None);
    assert_eq!(set.value_or("x", "d"), "d");
    assert_eq!(set.int_value("x", 3), 3);
    assert_eq!(set.double_value("x", 2.5), 2.5);
    assert!(set.bool_value("x", true));
    assert!(set.xml_value("x").is_none());
}

#[test]
fn b1_xml_values_are_single_line_text() {
    let set = PropertySet::new(false);
    let mut xml = XmlElement::new("window").unwrap();
    xml.set_attribute("title", "a \"b\"\nc").unwrap();
    let child = xml.create_new_child_element("size").unwrap();
    child.set_attribute("w", 640).unwrap();
    set.set_value("w", &xml);
    let text = set.value("w").unwrap();
    assert!(
        text.starts_with("<window ") && !text.contains(['\n', '\r']),
        "{text}"
    );
    assert!(set.xml_value("w").unwrap().is_equivalent_to(&xml, false));
    set.set_value("w", "<window");
    assert!(set.xml_value("w").is_none());
}

#[test]
fn b1_key_case_is_an_option() {
    let set = PropertySet::new(true);
    set.set_value("Größe", 1);
    set.set_value("GRÖSSE", 9); // "ß" has no one-letter upper case, so this is another key.
    set.set_value("GRÖßE", 2);
    assert_eq!(pairs(&set), owned(&[("Größe", "2"), ("GRÖSSE", "9")]));
    assert!(set.contains_key("größe") && set.remove_value("größe"));
    assert_eq!(set.int_value("grösse", 0), 9);

    let set = PropertySet::new(false);
    set.set_value("a", 1);
    assert!(!set.contains_key("A"));
    set.set_value("A", 2);
    assert_eq!(set.int_value("a", 0), 1);
}

#[test]
fn b1_empty_keys_are_ignored_syrp_choice() {
    let set = PropertySet::new(false);
    let count = count_changes(&set);
    assert!(!set.set_value("", 1));
    assert!(pairs(&set).is_empty());
    assert_eq!(count.load(Ordering::SeqCst), 0);
}

#[test]
fn b1_fallback_answers_missing_keys_only() {
    let shared = Arc::new(PropertySet::new(true));
    shared.set_value("Theme", "dark");
    shared.set_value("size", 10);
    let user = PropertySet::new(false);
    user.set_fallback(Some(shared.clone()));
    user.set_value("size", 12);
    // Each set applies its own key-case rule.
    assert_eq!(user.value("theme").as_deref(), Some("dark"));
    assert_eq!(user.int_value("size", 0), 12);
    assert!(!user.contains_key("theme"));
    assert_eq!(pairs(&user).len(), 1);
    user.remove_value("size");
    assert_eq!(user.int_value("size", 0), 10);
    assert!(Arc::ptr_eq(&user.fallback().unwrap(), &shared));
    user.set_fallback(None);
    assert_eq!(user.value("theme"), None);
}

#[test]
fn b1_fallback_chains_end_even_in_a_cycle() {
    let sets: Vec<_> = (0..3).map(|_| Arc::new(PropertySet::new(false))).collect();
    sets[2].set_value("deep", 1);
    for i in 0..3 {
        sets[i].set_fallback(Some(sets[(i + 1) % 3].clone()));
    }
    assert_eq!(sets[0].int_value("deep", 0), 1);
    assert_eq!(sets[0].value("missing"), None);
    // A set outside the cycle that leads into it.
    let outside = PropertySet::new(false);
    outside.set_fallback(Some(sets[0].clone()));
    assert_eq!(outside.value("missing"), None);
    sets[0].set_fallback(None);
}

#[test]
fn b1_callback_runs_once_per_change_without_the_lock() {
    let set = Arc::new(PropertySet::new(false));
    let count = count_changes(&set);
    let changes = |expected| assert_eq!(count.load(Ordering::SeqCst), expected);
    set.set_value("a", 1);
    changes(1);
    set.set_value("a", "1"); // The same text.
    set.remove_value("b");
    changes(1);
    let other = PropertySet::new(false);
    other.set_value("b", 1);
    other.set_value("c", 2);
    assert!(set.add_all_properties_from(&other));
    assert!(!set.add_all_properties_from(&other));
    assert!(!set.add_all_properties_from(&set));
    changes(2);
    set.restore_from_xml(&other.create_xml("t").unwrap())
        .unwrap();
    assert_eq!(pairs(&set), pairs(&other));
    changes(3);
    set.restore_from_xml(&other.create_xml("t").unwrap())
        .unwrap();
    changes(3);
    assert!(set.clear() && !set.clear());
    changes(4);

    // The callback can read, change and even replace the callback of its own set.
    set.set_change_callback(|set| {
        set.remove_change_callback();
        let n = set.int_value("n", 0);
        set.set_value("n", n + 1);
    });
    set.set_value("n", 1);
    assert_eq!(set.int_value("n", 0), 2);
}

#[test]
fn b1_threads_share_one_set() {
    let set = Arc::new(PropertySet::new(false));
    let count = count_changes(&set);
    let barrier = Arc::new(Barrier::new(4));
    let threads: Vec<_> = (0..4)
        .map(|t| {
            let (set, barrier) = (set.clone(), barrier.clone());
            std::thread::spawn(move || {
                barrier.wait();
                for i in 0..100 {
                    set.set_value(&format!("{t}-{i}"), i);
                    assert_eq!(set.int_value(&format!("{t}-{i}"), -1), i);
                }
            })
        })
        .collect();
    threads.into_iter().for_each(|t| t.join().unwrap());
    assert_eq!(pairs(&set).len(), 400);
    assert_eq!(count.load(Ordering::SeqCst), 400);
}

#[test]
fn b1_xml_layout_is_pinned() {
    let set = PropertySet::new(false);
    set.set_value("b", "x < \"y\"\n");
    set.set_value("a key", "");
    let xml = set.create_xml("settings").unwrap();
    let format = syrp_var::TextFormat::new().single_line().without_header();
    assert_eq!(
        xml.to_string(&format),
        "<settings><property name=\"b\" value=\"x &lt; &quot;y&quot;&#10;\"/>\
         <property name=\"a key\" value=\"\"/></settings>"
    );
    let err = set.create_xml("not a tag").unwrap_err();
    assert_eq!(err.kind(), StateErrorKind::InvalidXmlName);
}

#[test]
fn b1_restore_rejects_other_xml_and_keeps_the_set() {
    let set = PropertySet::new(false);
    set.set_value("kept", 1);
    let count = count_changes(&set);
    for bad in [
        "<s a=\"1\"/>",
        "<s>text</s>",
        "<s><other name=\"a\" value=\"b\"/></s>",
        "<s><property name=\"a\"/></s>",
        "<s><property value=\"a\"/></s>",
        "<s><property name=\"\" value=\"a\"/></s>",
        "<s><property name=\"a\" value=\"b\" more=\"c\"/></s>",
        "<s><property name=\"a\" value=\"b\"><x/></property></s>",
        "<s><property name=\"a\" value=\"1\"/><property name=\"a\" value=\"2\"/></s>",
    ] {
        let err = (set.restore_from_xml(&XmlDocument::parse(bad).unwrap())).unwrap_err();
        assert_eq!(err.kind(), StateErrorKind::InvalidProperties, "{bad}");
        assert_eq!(err.code().as_str(), "SYRP-STATE-0023");
    }
    assert_eq!(pairs(&set), owned(&[("kept", "1")]));
    assert_eq!(count.load(Ordering::SeqCst), 0);
}

#[test]
fn b1_restore_into_a_case_ignoring_set_keeps_the_last_match() {
    let set = PropertySet::new(false);
    set.set_value("a", 1);
    set.set_value("b", 2);
    set.set_value("A", 3);
    let folded = PropertySet::new(true);
    folded
        .restore_from_xml(&set.create_xml("s").unwrap())
        .unwrap();
    assert_eq!(pairs(&folded), owned(&[("a", "3"), ("b", "2")]));
}

#[test]
fn b1_clone_copies_values_and_fallback_but_no_callback() {
    let fallback = Arc::new(PropertySet::new(false));
    fallback.set_value("f", 1);
    let set = PropertySet::new(true);
    set.set_value("a", 1);
    set.set_fallback(Some(fallback));
    let count = count_changes(&set);
    let copy = set.clone();
    copy.set_value("A", 2);
    assert_eq!(copy.int_value("f", 0), 1);
    assert_eq!((set.int_value("a", 0), copy.int_value("a", 0)), (1, 2));
    assert_eq!(count.load(Ordering::SeqCst), 0);
    assert!(!format!("{set:?}").contains("\"a\""));
}
