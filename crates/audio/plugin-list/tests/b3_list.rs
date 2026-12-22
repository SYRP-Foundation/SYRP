// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3: `KnownPluginList`: duplicates, blacklist, sorting, trees, callbacks and threads.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use syrp_plugin_list::{KnownPluginList, PluginDescription, SortMethod};
use syrp_sys::Time;

fn d(name: &str, format: &str, file: &str) -> PluginDescription {
    PluginDescription::new(name, format, file).with_uid(1)
}

fn names(list: &KnownPluginList) -> Vec<String> {
    list.types().iter().map(|t| t.name().to_owned()).collect()
}

fn counter(list: &KnownPluginList) -> Arc<AtomicUsize> {
    let count = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&count);
    list.on_change(Box::new(move || {
        seen.fetch_add(1, Ordering::SeqCst);
    }));
    count
}

#[test]
fn b3_list_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<KnownPluginList>();
}

#[test]
fn b3_add_type_replaces_a_duplicate_in_place() {
    let list = KnownPluginList::new();
    assert!(list.add_type(d("A", "VST3", "a")));
    assert!(list.add_type(d("B", "VST3", "b")));
    assert!(list.add_type(d("A2", "VST3", "a")));
    assert_eq!(names(&list), ["A2", "B"]);
    assert_eq!(list.num_types(), 2);
}

#[test]
fn b3_add_type_reports_false_for_an_equal_description() {
    let list = KnownPluginList::new();
    assert!(list.add_type(d("A", "VST3", "a")));
    assert!(!list.add_type(d("A", "VST3", "a")));
    // Same plugin in another format is a different plugin.
    assert!(list.add_type(d("A", "CLAP", "a")));
    assert_eq!(list.num_types(), 2);
}

#[test]
fn b3_remove_type_and_clear() {
    let list = KnownPluginList::new();
    list.add_type(d("A", "VST3", "a"));
    list.add_type(d("B", "VST3", "b"));
    list.add_to_blacklist("bad");
    assert!(list.remove_type(&d("renamed", "VST3", "a")));
    assert!(!list.remove_type(&d("A", "VST3", "a")));
    assert_eq!(names(&list), ["B"]);
    assert!(list.clear());
    assert!(!list.clear());
    assert_eq!(list.blacklisted_files(), ["bad"]);
}

#[test]
fn b3_lookup_by_file_and_identifier_string() {
    let list = KnownPluginList::new();
    let a = d("A", "VST3", "/p/a.vst3");
    list.add_type(a.clone());
    list.add_type(d("B", "VST3", "/p/b.vst3"));
    assert_eq!(list.type_for_file("/p/a.vst3"), Some(a.clone()));
    assert_eq!(list.type_for_file("/P/A.VST3"), None);
    assert_eq!(
        list.type_for_identifier_string(&a.identifier_string()),
        Some(a)
    );
    assert_eq!(list.type_for_identifier_string("nope"), None);
}

#[test]
fn b3_blacklist_rules() {
    let list = KnownPluginList::new();
    assert!(list.add_to_blacklist("x"));
    assert!(!list.add_to_blacklist("x"));
    assert!(list.add_to_blacklist("y"));
    assert_eq!(list.blacklisted_files(), ["x", "y"]);
    assert!(list.remove_from_blacklist("x"));
    assert!(!list.remove_from_blacklist("x"));
    assert!(list.clear_blacklist());
    assert!(!list.clear_blacklist());
}

#[test]
fn b3_is_listed_or_blacklisted_checks_format_for_listed_but_not_blacklisted() {
    let list = KnownPluginList::new();
    list.add_type(d("A", "VST3", "/p/a"));
    list.add_to_blacklist("/p/bad");
    assert!(list.is_listed_or_blacklisted("/p/a", "VST3"));
    assert!(!list.is_listed_or_blacklisted("/p/a", "CLAP"));
    assert!(list.is_listed_or_blacklisted("/p/bad", "CLAP"));
    assert!(!list.is_listed_or_blacklisted("/p/other", "VST3"));
}

fn sample() -> KnownPluginList {
    let list = KnownPluginList::new();
    let items = [
        ("delta", "VST3", "/lib/b/delta.vst3", "Reverb", "Zed", 10),
        ("Alpha", "CLAP", "/lib/a/alpha.clap", "delay", "acme", 30),
        (
            "charlie",
            "VST3",
            "/lib/a/charlie.vst3",
            "Reverb",
            "Acme",
            20,
        ),
        ("Bravo", "LV2", "urn:bravo", "", "", 0),
    ];
    for (i, (name, format, file, category, maker, time)) in items.into_iter().enumerate() {
        list.add_type(
            PluginDescription::new(name, format, file)
                .with_uid(i as u32)
                .with_category(category)
                .with_manufacturer(maker)
                .with_last_info_update_time(Time::from_millis(time)),
        );
    }
    list
}

#[test]
fn b3_sort_methods_order_as_documented() {
    let cases = [
        (
            SortMethod::DefaultOrder,
            true,
            ["Alpha", "Bravo", "charlie", "delta"],
        ),
        (
            SortMethod::DefaultOrder,
            false,
            ["delta", "charlie", "Bravo", "Alpha"],
        ),
        // Equal keys keep their order (delta before charlie; Alpha before charlie).
        (
            SortMethod::Category,
            true,
            ["Bravo", "Alpha", "delta", "charlie"],
        ),
        (
            SortMethod::Manufacturer,
            true,
            ["Bravo", "Alpha", "charlie", "delta"],
        ),
        (
            SortMethod::Format,
            true,
            ["Alpha", "Bravo", "delta", "charlie"],
        ),
        (
            SortMethod::FolderHierarchy,
            true,
            ["Bravo", "Alpha", "charlie", "delta"],
        ),
        (
            SortMethod::MostRecentlyUsed,
            true,
            ["Alpha", "charlie", "delta", "Bravo"],
        ),
    ];
    for (method, forwards, want) in cases {
        let list = sample();
        list.sort(method, forwards);
        assert_eq!(names(&list), want, "{method:?} forwards={forwards}");
    }
}

#[test]
fn b3_sort_is_stable_and_backwards_keeps_ties_in_order() {
    let list = sample();
    list.sort(SortMethod::Category, false);
    // Backwards: "reverb" group first, ties (delta, charlie) in their original order.
    assert_eq!(names(&list), ["delta", "charlie", "Alpha", "Bravo"]);
}

#[test]
fn b3_sort_reports_whether_the_order_changed() {
    let list = sample();
    assert!(list.sort(SortMethod::DefaultOrder, true));
    assert!(!list.sort(SortMethod::DefaultOrder, true));
}

#[test]
fn b3_tree_groups_by_value_with_unknown_folder() {
    let list = sample();
    let tree = list.create_tree(SortMethod::Category);
    let shape: Vec<(&str, &[usize])> = tree
        .sub_folders()
        .iter()
        .map(|f| (f.name(), f.plugin_indices()))
        .collect();
    // Indices are positions in types(): delta 0, Alpha 1, charlie 2, Bravo 3.
    assert_eq!(
        shape,
        [
            ("Unknown", &[3][..]),
            ("delay", &[1][..]),
            ("Reverb", &[0, 2][..])
        ]
    );
    assert!(tree.plugin_indices().is_empty());
    assert_eq!(
        names(&list)[0],
        "delta",
        "create_tree does not reorder the list"
    );
}

#[test]
fn b3_tree_folder_hierarchy_nests_by_path() {
    let list = sample();
    let tree = list.create_tree(SortMethod::FolderHierarchy);
    assert_eq!(
        tree.plugin_indices(),
        [3],
        "a plugin with no folder sits in the root"
    );
    let lib = &tree.sub_folders()[0];
    assert_eq!(lib.name(), "lib");
    let inner: Vec<_> = lib
        .sub_folders()
        .iter()
        .map(|f| (f.name(), f.plugin_indices()))
        .collect();
    assert_eq!(inner, [("a", &[1, 2][..]), ("b", &[0][..])]);
}

#[test]
fn b3_tree_flat_for_default_order() {
    let tree = sample().create_tree(SortMethod::DefaultOrder);
    assert!(tree.sub_folders().is_empty());
    assert_eq!(tree.plugin_indices(), [1, 3, 2, 0]);
}

#[test]
fn b3_on_change_fires_once_per_changing_call() {
    let list = KnownPluginList::new();
    let count = counter(&list);
    list.add_type(d("A", "VST3", "a")); // 1
    list.add_type(d("A", "VST3", "a")); // no change
    list.add_to_blacklist("x"); // 2
    list.add_to_blacklist("x"); // no change
    list.sort(SortMethod::DefaultOrder, true); // already in order
    list.remove_type(&d("A", "VST3", "a")); // 3
    list.clear(); // empty, no change
    list.clear_blacklist(); // 4
    assert_eq!(count.load(Ordering::SeqCst), 4);
}

#[test]
fn b3_callback_runs_on_the_calling_thread_and_may_use_the_list() {
    let list = Arc::new(KnownPluginList::new());
    let seen = Arc::new(AtomicUsize::new(0));
    let (l2, s2) = (Arc::clone(&list), Arc::clone(&seen));
    list.on_change(Box::new(move || {
        s2.store(l2.num_types(), Ordering::SeqCst);
    }));
    list.add_type(d("A", "VST3", "a"));
    assert_eq!(seen.load(Ordering::SeqCst), 1);
}

#[test]
fn b3_scanning_thread_can_add_while_another_reads() {
    let list = Arc::new(KnownPluginList::new());
    let writer = {
        let list = Arc::clone(&list);
        std::thread::spawn(move || {
            for i in 0..200 {
                list.add_type(PluginDescription::new("p", "VST3", format!("/p/{i}")).with_uid(i));
            }
        })
    };
    while !writer.is_finished() {
        let _ = list.types();
    }
    writer.join().unwrap();
    assert_eq!(list.num_types(), 200);
}

#[test]
fn b3_callback_that_changes_the_list_does_not_deadlock_or_renotify_itself() {
    let list = Arc::new(KnownPluginList::new());
    let own = Arc::new(AtomicUsize::new(0));
    let (l2, o2) = (Arc::clone(&list), Arc::clone(&own));
    list.on_change(Box::new(move || {
        o2.fetch_add(1, Ordering::SeqCst);
        l2.add_to_blacklist("from-callback");
    }));
    let other = counter(&list);
    list.add_type(d("A", "VST3", "a"));
    assert_eq!(list.blacklisted_files(), ["from-callback"]);
    assert_eq!(
        own.load(Ordering::SeqCst),
        1,
        "not told about its own change"
    );
    assert_eq!(
        other.load(Ordering::SeqCst),
        2,
        "the other callback hears both changes"
    );
}

#[test]
fn b3_comparing_lists_from_two_threads_in_opposite_order_does_not_deadlock() {
    let a = Arc::new(KnownPluginList::new());
    let b = Arc::new(KnownPluginList::new());
    a.add_type(d("A", "VST3", "a"));
    b.add_type(d("B", "VST3", "b"));
    let t = {
        let (a, b) = (Arc::clone(&a), Arc::clone(&b));
        std::thread::spawn(move || (0..20_000).filter(|_| *a == *b).count())
    };
    let here = (0..20_000).filter(|_| *b == *a).count();
    assert_eq!((here, t.join().unwrap()), (0, 0));
}
