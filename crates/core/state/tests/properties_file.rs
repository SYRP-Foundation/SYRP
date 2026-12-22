//! WP-1.2-06 B3 and B4: `PropertiesFile`.

use std::cell::Cell;
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use syrp_io::{File, TemporaryFile};
use syrp_loop_api::ManualLoop;
use syrp_state::{
    Diagnostic, PropertiesFile, PropertiesFileOptions, StateErrorKind, StorageFormat, StreamError,
};

const FORMATS: [StorageFormat; 3] = [
    StorageFormat::Xml,
    StorageFormat::Binary,
    StorageFormat::CompressedBinary,
];

/// A new folder, deleted on drop.
struct Dir(TemporaryFile);

impl Dir {
    fn new() -> Self {
        let dir = Self(TemporaryFile::new("_settings", Default::default()).unwrap());
        dir.0.file().create_directory().unwrap();
        dir
    }

    fn file(&self, name: &str) -> File {
        self.0.file().child_file(name)
    }

    fn names(&self) -> Vec<String> {
        let entries = std::fs::read_dir(self.0.file()).unwrap();
        let name = |e: std::io::Result<std::fs::DirEntry>| e.unwrap().file_name();
        let mut names: Vec<_> = (entries.map(name))
            .map(|n| n.into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = self.0.file().delete_recursively(false);
    }
}

/// Options that save only when asked.
fn manual() -> PropertiesFileOptions {
    PropertiesFileOptions::new("App").with_milliseconds_before_saving(-1)
}

fn open(lp: &Rc<ManualLoop>, file: &File, options: PropertiesFileOptions) -> PropertiesFile {
    lp.with_token(|mt| PropertiesFile::with_file(file.clone(), options, lp.clone(), mt))
}

fn stored(file: &File, key: &str) -> Option<String> {
    let settings = open(&Rc::new(ManualLoop::new()), file, manual());
    assert!(settings.is_valid_file());
    settings.properties().value(key)
}

fn kind(result: Result<(), StreamError>) -> StateErrorKind {
    match result {
        Err(StreamError::State(e)) => e.kind(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn b3_every_format_round_trips_and_is_recognised() {
    let (dir, lp) = (Dir::new(), Rc::new(ManualLoop::new()));
    let file = dir.file("App.settings");
    for format in FORMATS {
        let first = open(&lp, &file, manual().with_storage_format(format));
        first.properties().clear();
        first
            .properties()
            .set_value("z", "line\r\n\ttab \u{1} é <&\">");
        first.properties().set_value("a b", "");
        first.save().unwrap();
        assert_eq!(dir.names(), ["App.settings"], "no temporary file is left");
        // Whatever format the options name, the file is read.
        for other in FORMATS {
            let again = open(&lp, &file, manual().with_storage_format(other));
            assert!(again.is_valid_file() && !again.needs_to_be_saved());
            let expected = first.properties().all_properties();
            assert_eq!(again.properties().all_properties(), expected);
        }
    }
}

#[test]
fn b3_layouts_are_pinned() {
    let (dir, lp) = (Dir::new(), Rc::new(ManualLoop::new()));
    let file = dir.file("f");
    let save = |format| {
        let settings = open(&lp, &file, manual().with_storage_format(format));
        settings.properties().set_value("gain", 0.5);
        settings.save().unwrap();
        file.load_file_as_data().unwrap()
    };
    let xml = String::from_utf8(save(StorageFormat::Xml)).unwrap();
    assert_eq!(
        xml.lines().collect::<Vec<_>>(),
        [
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>",
            "<properties>",
            "  <property name=\"gain\" value=\"0.5\"/>",
            "</properties>",
        ]
    );
    let binary = save(StorageFormat::Binary);
    assert_eq!(binary, b"SyrpProp\x01\x00\x01\x04gain\x030.5");
    let compressed = save(StorageFormat::CompressedBinary);
    assert_eq!(compressed[..2], [0x1f, 0x8b]);
}

#[test]
fn b3_a_missing_file_is_a_valid_empty_set() {
    let (dir, lp) = (Dir::new(), Rc::new(ManualLoop::new()));
    let settings = open(
        &lp,
        &dir.file("deep/er/f"),
        manual().with_process_lock(true),
    );
    assert!(settings.is_valid_file() && !settings.needs_to_be_saved());
    assert!(settings.properties().all_properties().is_empty());
    assert!(dir.names().is_empty(), "opening creates nothing");
    settings.properties().set_value("a", 1);
    settings.save().unwrap();
    assert_eq!(stored(settings.file(), "a").as_deref(), Some("1"));
}

#[test]
fn b3_new_uses_the_default_file() {
    let (dir, lp) = (Dir::new(), Rc::new(ManualLoop::new()));
    let options = manual().with_base_directory(dir.0.file().clone());
    let expected = options.default_file().unwrap();
    let settings = lp.with_token(|mt| PropertiesFile::new(options, lp.clone(), mt));
    assert_eq!(settings.unwrap().file(), &expected);
    let unnamed = PropertiesFileOptions::new("");
    let err = lp.with_token(|mt| PropertiesFile::new(unnamed, lp.clone(), mt));
    assert_eq!(
        err.unwrap_err().kind(),
        StateErrorKind::MissingApplicationName
    );
}

#[test]
fn b3_corrupt_files_are_empty_and_not_valid() {
    let (dir, lp) = (Dir::new(), Rc::new(ManualLoop::new()));
    let file = dir.file("f");
    let other_version = b"SyrpProp\x02\x00\x00";
    let bad: [&[u8]; 12] = [
        b"",
        b"hello",
        b"<properties>",
        b"<settings/>",
        b"<properties><other/></properties>",
        b"SyrpProp",
        other_version,
        b"SyrpProp\x01\x00\x00extra",
        b"SyrpProp\x01\x00\x01\x00\x00",           // An empty key.
        b"SyrpProp\x01\x00\x02\x01a\x00\x01a\x00", // The same key twice.
        b"SyrpProp\x01\x00\x01\x01\xff\x00",       // Not UTF-8.
        b"SyrpProp\x01\x00\xff\xff\xff\xff\xff\xff\x7f", // A forged count.
    ];
    for bytes in bad {
        file.replace_with_data(bytes).unwrap();
        let settings = open(&lp, &file, manual());
        assert!(!settings.is_valid_file(), "{bytes:?}");
        assert!(settings.properties().all_properties().is_empty());
        let expected = if bytes == other_version {
            StateErrorKind::UnsupportedBinaryVersion
        } else {
            StateErrorKind::InvalidProperties
        };
        assert_eq!(kind(settings.reload()), expected, "{bytes:?}");
        drop(settings);
        // Opening and closing leaves the bad file for the user to recover.
        assert_eq!(file.load_file_as_data().unwrap(), bytes);
    }
    // A folder cannot be read as a file.
    let settings = open(&lp, dir.0.file(), manual());
    assert!(!settings.is_valid_file());
}

#[test]
fn b3_do_not_save_succeeds_without_writing() {
    let (dir, lp) = (Dir::new(), Rc::new(ManualLoop::new()));
    let settings = open(&lp, &dir.file("f"), manual().with_do_not_save(true));
    settings.properties().set_value("a", 1);
    settings.save().unwrap();
    assert!(!settings.needs_to_be_saved());
    settings.properties().set_value("a", 2);
    drop(settings);
    assert!(dir.names().is_empty());
}

#[test]
fn b3_a_failed_save_keeps_the_mark() {
    let (dir, lp) = (Dir::new(), Rc::new(ManualLoop::new()));
    let blocker = dir.file("blocker");
    blocker.create().unwrap();
    let settings = open(&lp, &blocker.child_file("f"), manual());
    settings.properties().set_value("a", 1);
    let err = settings.save_if_needed().unwrap_err();
    assert!(matches!(err, StreamError::Io(_)), "{err}");
    assert!(err.code().as_str().starts_with("SYRP-IO-"));
    assert!(settings.needs_to_be_saved());
}

#[cfg(unix)]
#[test]
fn b3_a_save_keeps_links_and_permissions_syrp_choice() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, lp) = (Dir::new(), Rc::new(ManualLoop::new()));
    let (real, link) = (dir.file("real"), dir.file("link"));
    open(&lp, &real, manual()).save().unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::os::unix::fs::symlink("real", &link).unwrap();
    let settings = open(&lp, &link, manual());
    settings.properties().set_value("a", 1);
    settings.save().unwrap();
    assert!(link.is_symbolic_link().unwrap());
    assert_eq!(stored(&real, "a").as_deref(), Some("1"));
    let mode = std::fs::metadata(&real).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn b3_saving_waits_for_the_process_lock() {
    let dir = Dir::new();
    let file = dir.file("f");
    let lock = std::fs::File::create(dir.file("f.lock")).unwrap();
    lock.lock().unwrap();
    let (saved, wait) = std::sync::mpsc::channel();
    let path = file.clone();
    let saver = std::thread::spawn(move || {
        let lp = Rc::new(ManualLoop::new());
        let settings = open(&lp, &path, manual().with_process_lock(true));
        settings.properties().set_value("a", 1);
        settings.save().unwrap();
        saved.send(()).unwrap();
    });
    assert!(wait.recv_timeout(Duration::from_millis(200)).is_err());
    assert!(!file.exists().unwrap());
    lock.unlock().unwrap();
    wait.recv_timeout(Duration::from_secs(60)).unwrap();
    saver.join().unwrap();
    assert_eq!(stored(&file, "a").as_deref(), Some("1"));
}

const CHILD: &str = "SYRP_TEST_PROPERTIES_CHILD";

#[test]
fn b3_two_processes_never_mix_their_writes() {
    if let Some(path) = std::env::var_os(CHILD) {
        return save_and_check(&File::new(path).unwrap());
    }
    let dir = Dir::new();
    let file = dir.file("f");
    let child = || {
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "b3_two_processes_never_mix_their_writes"])
            .env(CHILD, file.full_path_name())
            .spawn()
            .unwrap()
    };
    let children = [child(), child()];
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    assert_eq!(dir.names(), ["f", "f.lock"]);
}

/// Each save writes one value under many keys, so a mixture would show.
fn save_and_check(file: &File) {
    let lp = Rc::new(ManualLoop::new());
    let settings = open(&lp, file, manual().with_process_lock(true));
    for round in 0..30 {
        let value = format!("{}-{round}", std::process::id());
        for key in 0..200 {
            settings
                .properties()
                .set_value(&key.to_string(), value.as_str());
        }
        settings.save().unwrap();
        settings.reload().unwrap();
        let all = settings.properties().all_properties();
        assert_eq!(all.len(), 200);
        assert!(all.iter().all(|(_, v)| *v == all[0].1), "{all:?}");
    }
}

#[test]
fn b4_changes_mark_the_file_and_broadcast_once() {
    let (dir, lp) = (Dir::new(), Rc::new(ManualLoop::new()));
    let settings = open(&lp, &dir.file("f"), manual());
    let count = Rc::new(Cell::new(0));
    let c = count.clone();
    let _sub = lp.with_token(|mt| {
        let changes = settings.change_broadcaster();
        changes.subscribe(mt, move |_mt, ()| c.set(c.get() + 1))
    });
    settings.properties().set_value("a", 1);
    settings.properties().set_value("b", 1);
    assert!(settings.needs_to_be_saved());
    assert_eq!(count.get(), 0);
    lp.run_until_idle().unwrap();
    assert_eq!(count.get(), 1);
    settings.save_if_needed().unwrap();
    assert!(!settings.needs_to_be_saved());
    settings.properties().set_value("a", "1"); // No change.
    lp.run_until_idle().unwrap();
    assert!(!settings.needs_to_be_saved());
    assert_eq!(count.get(), 1);
}

#[test]
fn b4_a_delayed_save_follows_the_last_change() {
    let (dir, lp) = (Dir::new(), Rc::new(ManualLoop::new()));
    let ms = |n| lp.advance(Duration::from_millis(n));
    let file = dir.file("f");
    let options = manual().with_milliseconds_before_saving(100);
    let settings = open(&lp, &file, options);
    let set = |n: i32| {
        settings.properties().set_value("n", n);
        lp.run_until_idle().unwrap();
    };
    set(1);
    ms(99);
    set(2); // Restarts the delay.
    ms(99);
    assert!(!file.exists().unwrap() && settings.needs_to_be_saved());
    ms(1);
    assert!(!settings.needs_to_be_saved());
    assert_eq!(stored(&file, "n").as_deref(), Some("2"));
    // The timer ran once, and the next change starts it again.
    file.delete_file().unwrap();
    ms(1000);
    assert!(!file.exists().unwrap());
    set(3);
    ms(100);
    assert_eq!(stored(&file, "n").as_deref(), Some("3"));
}

#[test]
fn b4_a_delayed_save_obeys_the_mark_and_ends_with_the_file() {
    let (dir, lp) = (Dir::new(), Rc::new(ManualLoop::new()));
    let file = dir.file("f");
    let options = manual().with_milliseconds_before_saving(100);
    let settings = open(&lp, &file, options);
    settings.properties().set_value("n", 1);
    lp.run_until_idle().unwrap();
    settings.set_needs_to_be_saved(false);
    lp.advance(Duration::from_millis(200));
    assert!(!file.exists().unwrap());

    settings.properties().set_value("n", 2);
    lp.run_until_idle().unwrap();
    let set = settings.properties().clone();
    drop(settings); // Saves now.
    assert_eq!(stored(&file, "n").as_deref(), Some("2"));
    set.set_value("n", 3);
    lp.run_until_idle().unwrap();
    assert_eq!(
        lp.advance(Duration::from_millis(200)),
        0,
        "no timer is left"
    );
    assert_eq!(stored(&file, "n").as_deref(), Some("2"));
}

#[test]
fn b4_changes_from_another_thread_are_saved_after_the_delay() {
    let (dir, lp) = (Dir::new(), Rc::new(ManualLoop::new()));
    let file = dir.file("f");
    let settings = open(&lp, &file, manual().with_milliseconds_before_saving(5));
    let set = settings.properties().clone();
    std::thread::spawn(move || set.set_value("n", 1))
        .join()
        .unwrap();
    lp.run_until_idle().unwrap();
    lp.advance(Duration::from_millis(5));
    assert_eq!(stored(&file, "n").as_deref(), Some("1"));
}

#[test]
fn b4_zero_saves_at_once_and_negative_never_does() {
    let (dir, lp) = (Dir::new(), Rc::new(ManualLoop::new()));
    let (now, never) = (dir.file("now"), dir.file("never"));
    let at_once = open(&lp, &now, manual().with_milliseconds_before_saving(0));
    at_once.properties().set_value("n", 1);
    assert!(!at_once.needs_to_be_saved());
    assert_eq!(stored(&now, "n").as_deref(), Some("1"));

    let by_hand = open(&lp, &never, manual());
    by_hand.properties().set_value("n", 1);
    lp.run_until_idle().unwrap();
    lp.advance(Duration::from_secs(3600));
    assert!(by_hand.needs_to_be_saved() && !never.exists().unwrap());
    drop(by_hand);
    assert_eq!(stored(&never, "n").as_deref(), Some("1"));
}

#[test]
fn b4_reload_replaces_the_values() {
    let (dir, lp) = (Dir::new(), Rc::new(ManualLoop::new()));
    let file = dir.file("f");
    // Saving at once must not write the reloaded values back or wait for itself.
    let settings = open(&lp, &file, manual().with_milliseconds_before_saving(0));
    settings.properties().set_value("a", 1);
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    settings.properties().set_change_callback(move |_| {
        c.fetch_add(1, Ordering::SeqCst);
    });

    open(&lp, &file, manual()).properties().set_value("b", 2);
    settings.set_needs_to_be_saved(true);
    settings.reload().unwrap();
    assert!(!settings.needs_to_be_saved());
    assert_eq!(settings.properties().int_value("b", 0), 2);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    settings.reload().unwrap(); // Nothing new.
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    file.replace_with_text("broken").unwrap();
    assert_eq!(kind(settings.reload()), StateErrorKind::InvalidProperties);
    assert!(!settings.is_valid_file());
    assert_eq!(settings.properties().int_value("b", 0), 2);
    settings.save().unwrap();
    settings.reload().unwrap();
    assert!(settings.is_valid_file());
    file.delete_file().unwrap();
    settings.reload().unwrap();
    assert!(settings.properties().all_properties().is_empty());
}

#[test]
fn b4_dropping_ignores_a_failed_save() {
    let (dir, lp) = (Dir::new(), Rc::new(ManualLoop::new()));
    let blocker = dir.file("blocker");
    blocker.create().unwrap();
    let settings = open(&lp, &blocker.child_file("f"), manual());
    settings.properties().set_value("a", 1);
    drop(settings);
    assert_eq!(dir.names(), ["blocker"]);
}
