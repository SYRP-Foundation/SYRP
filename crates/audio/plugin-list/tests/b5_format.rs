// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B5: the format trait, `FormatManager` and `FakeFormat`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use syrp_plugin_list::{
    Diagnostic, FakeFormat, FormatManager, KnownPluginList, PluginDescription, PluginFormatHandler,
    PluginListError,
};

fn plugin(name: &str, format: &str, file: &str) -> PluginDescription {
    PluginDescription::new(name, format, file).with_uid(1)
}

fn manager() -> FormatManager {
    let mut m = FormatManager::new();
    m.add_format(Box::new(
        FakeFormat::new("Alpha")
            .with_file(
                "/a/one",
                vec![
                    plugin("One", "Alpha", "/a/one"),
                    plugin("Two", "Alpha", "/a/one").with_uid(2),
                ],
            )
            .with_file("/a/sub/deep", vec![plugin("Deep", "Alpha", "/a/sub/deep")])
            .with_failure("/a/bad", "damaged file")
            .with_default_search_paths(vec![PathBuf::from("/a")]),
    ));
    m.add_format(Box::new(
        FakeFormat::new("Beta").with_file("/a/one", vec![plugin("B", "Beta", "/a/one")]),
    ));
    m
}

#[test]
fn b5_manager_finds_formats_by_index_name_and_description() {
    let m = manager();
    assert_eq!(m.num_formats(), 2);
    assert_eq!(
        m.format(1).map(|f| f.name().to_owned()),
        Some("Beta".to_owned())
    );
    assert!(m.format(2).is_none());
    assert!(m.format_by_name("Alpha").is_some());
    assert!(m.format_by_name("alpha").is_none());
    let d = plugin("X", "Beta", "x");
    assert_eq!(
        m.format_for(&d).map(|f| f.name().to_owned()),
        Some("Beta".to_owned())
    );
    assert!(m.format_for(&plugin("X", "Gamma", "x")).is_none());
}

#[test]
fn b5_find_all_types_for_file_tries_every_format_and_fills_the_list() {
    let m = manager();
    let list = KnownPluginList::new();
    let found = m
        .find_all_types_for_file(&list, Path::new("/a/one"))
        .unwrap();
    let names: Vec<_> = found.iter().map(|d| d.name().to_owned()).collect();
    assert_eq!(names, ["One", "Two", "B"]);
    assert_eq!(list.num_types(), 3);
}

#[test]
fn b5_a_file_no_format_knows_gives_nothing() {
    let list = KnownPluginList::new();
    assert!(
        manager()
            .find_all_types_for_file(&list, Path::new("/nope"))
            .unwrap()
            .is_empty()
    );
    assert_eq!(list.num_types(), 0);
}

#[test]
fn b5_a_failing_format_is_a_coded_error_when_nothing_else_found() {
    let list = KnownPluginList::new();
    let err = manager()
        .find_all_types_for_file(&list, Path::new("/a/bad"))
        .unwrap_err();
    assert_eq!(err.code().as_str(), "SYRP-PLUGIN-0104");
    assert!(
        matches!(&err, PluginListError::ScanFailed { file, message, .. } if file == "/a/bad" && message == "damaged file")
    );
}

#[test]
fn b5_a_failure_is_dropped_when_another_format_found_plugins() {
    let mut m = FormatManager::new();
    m.add_format(Box::new(FakeFormat::new("Bad").with_failure("/f", "no")));
    m.add_format(Box::new(
        FakeFormat::new("Good").with_file("/f", vec![plugin("G", "Good", "/f")]),
    ));
    let list = KnownPluginList::new();
    assert_eq!(
        m.find_all_types_for_file(&list, Path::new("/f"))
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn b5_blacklisted_files_are_skipped_without_scanning() {
    let mut m = FormatManager::new();
    let fake = FakeFormat::new("Alpha").with_file("/a/one", vec![plugin("One", "Alpha", "/a/one")]);
    m.add_format(Box::new(fake));
    let list = KnownPluginList::new();
    list.add_to_blacklist("/a/one");
    assert!(
        m.find_all_types_for_file(&list, Path::new("/a/one"))
            .unwrap()
            .is_empty()
    );
    assert_eq!(list.num_types(), 0);
}

#[test]
fn b5_search_paths_recursive_or_not() {
    let f = FakeFormat::new("Alpha")
        .with_file("/a/one", vec![])
        .with_file("/a/sub/deep", vec![])
        .with_file("/b/other", vec![]);
    let roots = [PathBuf::from("/a")];
    assert_eq!(
        f.search_paths_for_plugins(&roots, true, false),
        ["/a/one", "/a/sub/deep"]
    );
    assert_eq!(f.search_paths_for_plugins(&roots, false, false), ["/a/one"]);
    assert!(f.search_paths_for_plugins(&[], true, true).is_empty());
}

#[test]
fn b5_does_plugin_still_exist_follows_the_script() {
    let f = FakeFormat::new("Alpha").with_file("/a/one", vec![plugin("One", "Alpha", "/a/one")]);
    assert!(f.does_plugin_still_exist(&plugin("One", "Alpha", "/a/one")));
    assert!(!f.does_plugin_still_exist(&plugin("One", "Alpha", "/a/one").with_uid(9)));
    assert!(!f.does_plugin_still_exist(&plugin("One", "Alpha", "/gone")));
}

#[test]
fn b5_trait_defaults_and_fake_overrides() {
    let f = FakeFormat::new("F");
    assert!(
        !f.is_trivial_to_scan()
            && f.can_scan_in_process()
            && !f.requires_message_thread_for_creation()
    );
    assert!(
        FakeFormat::new("F")
            .with_trivial_scan(true)
            .is_trivial_to_scan()
    );
    assert_eq!(f.default_search_paths(), Vec::<PathBuf>::new());
}

#[test]
fn b5_fake_delay_and_scan_count() {
    let f = FakeFormat::new("F")
        .with_file("/x", vec![])
        .with_delay(Duration::from_millis(30));
    let start = Instant::now();
    f.find_all_types_for_file(Path::new("/x")).unwrap();
    f.find_all_types_for_file(Path::new("/x")).unwrap();
    assert!(start.elapsed() >= Duration::from_millis(50));
    assert_eq!(f.scan_count(), 2);
}

#[test]
fn b5_fake_crash_panics_and_still_counts() {
    let f = FakeFormat::new("F").with_crash("/boom");
    let result = std::panic::catch_unwind(|| f.find_all_types_for_file(Path::new("/boom")));
    assert!(result.is_err());
    assert_eq!(f.scan_count(), 1);
}
