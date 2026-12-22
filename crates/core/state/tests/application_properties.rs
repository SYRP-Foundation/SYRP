//! WP-1.2-06 B5: `ApplicationProperties`.

use std::rc::Rc;
use std::time::Duration;

use syrp_io::{File, TemporaryFile};
use syrp_loop_api::ManualLoop;
use syrp_state::{
    ApplicationProperties, PropertiesFile, PropertiesFileOptions, StateErrorKind, StreamError,
};

struct App {
    dir: TemporaryFile,
    lp: Rc<ManualLoop>,
    settings: ApplicationProperties,
}

impl App {
    fn new() -> Self {
        let dir = TemporaryFile::new("_app", Default::default()).unwrap();
        dir.file().create_directory().unwrap();
        let lp = Rc::new(ManualLoop::new());
        let settings = ApplicationProperties::new(lp.clone());
        settings.set_storage_parameters(
            PropertiesFileOptions::new("App")
                .with_milliseconds_before_saving(-1)
                .with_base_directory(dir.file().child_file("user"))
                .with_common_base_directory(dir.file().child_file("common")),
        );
        Self { dir, lp, settings }
    }

    fn user(&self) -> Rc<PropertiesFile> {
        self.lp
            .with_token(|mt| self.settings.user_settings(mt))
            .unwrap()
    }

    fn common(&self, or_user: bool) -> Rc<PropertiesFile> {
        let settings = &self.settings;
        (self.lp)
            .with_token(|mt| settings.common_settings(or_user, mt))
            .unwrap()
    }

    fn folder(&self, name: &str) -> File {
        self.dir.file().child_file(name)
    }

    /// Makes the common file one that cannot be written, for the superuser as well.
    fn block_common(&self) {
        #[cfg(not(windows))]
        self.folder("common").create().unwrap(); // A file where its folder should be.
        #[cfg(windows)]
        {
            let file = self.common(false).file().clone();
            file.create().unwrap();
            let mut permissions = std::fs::metadata(&file).unwrap().permissions();
            permissions.set_readonly(true);
            std::fs::set_permissions(&file, permissions).unwrap();
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.settings.close_files();
        let _ = self.dir.file().delete_recursively(false);
    }
}

#[test]
fn b5_options_are_required_first() {
    let lp = Rc::new(ManualLoop::new());
    let settings = ApplicationProperties::new(lp.clone());
    lp.with_token(|mt| {
        for result in [
            settings.user_settings(mt),
            settings.common_settings(true, mt),
        ] {
            assert_eq!(
                result.unwrap_err().kind(),
                StateErrorKind::NoStorageParameters
            );
        }
    });
    settings.save_if_needed().unwrap();
    settings.close_files().unwrap();
}

#[test]
fn b5_files_open_once_in_their_own_folders() {
    let app = App::new();
    let (user, common) = (app.user(), app.common(true));
    assert!(user.file().is_a_child_of(&app.folder("user")));
    assert!(common.file().is_a_child_of(&app.folder("common")));
    assert!(Rc::ptr_eq(&user, &app.user()));
    assert!(Rc::ptr_eq(&common, &app.common(false)));
}

#[test]
fn b5_common_settings_are_the_fallback_of_user_settings() {
    let app = App::new();
    let user = app.user();
    app.common(false).properties().set_value("theme", "dark");
    assert_eq!(user.properties().value_or("theme", ""), "dark");
    assert!(!user.needs_to_be_saved());
    user.properties().set_value("theme", "light");
    assert_eq!(app.common(false).properties().value_or("theme", ""), "dark");
}

#[test]
fn b5_an_unwritable_common_file_can_give_the_user_settings() {
    let app = App::new();
    app.block_common();
    assert!(Rc::ptr_eq(&app.common(true), &app.user()));
    let common = app.common(false);
    assert!(!Rc::ptr_eq(&common, &app.user()));

    // Both files are tried, and the failure is reported.
    common.properties().set_value("a", 1);
    app.user().properties().set_value("a", 2);
    let err = app.settings.save_if_needed().unwrap_err();
    assert!(matches!(err, StreamError::Io(_)), "{err}");
    assert!(common.needs_to_be_saved() && !app.user().needs_to_be_saved());
}

#[test]
fn b5_save_and_close_flush_both_files() {
    let app = App::new();
    app.user().properties().set_value("a", 1);
    app.common(false).properties().set_value("b", 2);
    app.settings.save_if_needed().unwrap();
    assert!(!app.user().needs_to_be_saved() && !app.common(false).needs_to_be_saved());

    let old = app.user();
    old.properties().set_value("a", 3);
    app.settings.close_files().unwrap();
    assert!(!Rc::ptr_eq(&old, &app.user()));
    assert_eq!(app.user().properties().int_value("a", 0), 3);
    assert_eq!(app.user().properties().int_value("b", 0), 2);
}

#[test]
fn b5_new_options_apply_to_files_opened_later_syrp_choice() {
    let app = App::new();
    let first = app.user();
    let options = app.settings.storage_parameters().unwrap();
    let options = options
        .with_folder_name("Other")
        .with_milliseconds_before_saving(10);
    app.settings.set_storage_parameters(options);
    assert!(Rc::ptr_eq(&first, &app.user()));
    app.settings.close_files().unwrap();
    let second = app.user();
    assert_ne!(first.file(), second.file());
    second.properties().set_value("a", 1);
    app.lp.run_until_idle().unwrap();
    app.lp.advance(Duration::from_millis(10));
    assert!(!second.needs_to_be_saved() && second.file().exists().unwrap());
}
