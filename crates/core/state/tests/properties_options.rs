//! WP-1.2-06 B2: `PropertiesFileOptions` and the default file.

use std::path::PathBuf;

use syrp_io::{File, SpecialLocation};
use syrp_state::{Diagnostic, PropertiesFileOptions, StateErrorKind};

fn base() -> File {
    File::special_location(SpecialLocation::TempDirectory).unwrap()
}

/// The default file's path below the base folder, without the macOS library sub-folder.
fn below(options: PropertiesFileOptions) -> PathBuf {
    let options = options.with_base_directory(base());
    let path = options.default_file().unwrap().relative_path_from(&base());
    if cfg!(target_os = "macos") {
        return path.strip_prefix("Application Support").unwrap().into();
    }
    path
}

fn named(name: &str) -> PropertiesFileOptions {
    PropertiesFileOptions::new(name).with_folder_name("Co")
}

fn co(name: &str) -> PathBuf {
    PathBuf::from("Co").join(name)
}

#[test]
fn b2_suffix_with_a_dot_replaces_the_extension() {
    let file = |suffix: &str| below(named("MyApp.exe").with_filename_suffix(suffix));
    assert_eq!(file(".settings"), co("MyApp.settings"));
    assert_eq!(file("settings"), co("MyApp.exe.settings"));
}

#[test]
fn b2_an_empty_suffix_adds_nothing_syrp_choice() {
    assert_eq!(below(named("App.x").with_filename_suffix("")), co("App.x"));
    assert_eq!(below(named(".app")), co(".app.settings"));
}

#[test]
fn b2_an_empty_folder_is_the_application_name_except_on_macos() {
    let path = below(PropertiesFileOptions::new("App"));
    let folder = if cfg!(target_os = "macos") { "" } else { "App" };
    assert_eq!(path, PathBuf::from(folder).join("App.settings"));
}

#[test]
fn b2_names_cannot_leave_the_base_folder_syrp_choice() {
    let path = below(named("a/../b:c").with_folder_name("/../Co\\.\\In:ner/.."));
    let folder = PathBuf::from("Co").join("Inner");
    assert_eq!(path, folder.join("a..settings"));
    let path = below(named("App").with_filename_suffix("/../../x"));
    assert!(
        path.starts_with("Co") && path.components().count() == 2,
        "{path:?}"
    );
}

#[test]
fn b2_an_application_name_is_required() {
    for name in ["", "  ", "/", "..", "?*"] {
        let err = named(name).default_file().unwrap_err();
        assert_eq!(
            err.kind(),
            StateErrorKind::MissingApplicationName,
            "{name:?}"
        );
        assert_eq!(err.code().as_str(), "SYRP-STATE-0024");
    }
}

#[test]
fn b2_each_base_folder_replaces_its_own_platform_folder() {
    let user = named("App").with_base_directory(base().child_file("user"));
    let options = user.with_common_base_directory(base().child_file("common"));
    let common = options.clone().with_common_to_all_users(true);
    for (options, name) in [(options, "user"), (common, "common")] {
        let file = options.default_file().unwrap();
        assert!(file.is_a_child_of(&base().child_file(name)), "{file:?}");
    }
}

#[test]
fn b2_platform_folders_for_one_user_and_for_all_syrp_choice() {
    // On Linux these are the XDG folders, where JUCE's documentation names the home folder.
    for (common, location) in [
        (false, SpecialLocation::UserApplicationData),
        (true, SpecialLocation::CommonApplicationData),
    ] {
        let options = named("App").with_common_to_all_users(common);
        let mut dir = File::special_location(location).unwrap();
        if cfg!(target_os = "macos") {
            dir = dir.child_file("Application Support");
        }
        let expected = dir.child_file("Co").child_file("App.settings");
        assert_eq!(options.default_file().unwrap(), expected);
    }
}
