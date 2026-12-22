//! WP-1.2-06 B6: random settings files, damaged files and saving from several threads.

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::{Arc, Barrier};

use proptest::prelude::*;
use syrp_io::{File, TemporaryFile};
use syrp_loop_api::ManualLoop;
use syrp_state::{PropertiesFile, PropertiesFileOptions, StorageFormat};

fn temporary() -> TemporaryFile {
    TemporaryFile::new(".settings", Default::default()).unwrap()
}

fn open(file: &File, options: PropertiesFileOptions) -> PropertiesFile {
    let lp = Rc::new(ManualLoop::new());
    lp.with_token(|mt| PropertiesFile::with_file(file.clone(), options, lp.clone(), mt))
}

fn options(format: StorageFormat) -> PropertiesFileOptions {
    PropertiesFileOptions::new("App")
        .with_milliseconds_before_saving(-1)
        .with_storage_format(format)
}

/// Any text at all, control characters and noncharacters included.
fn text(min: usize) -> impl Strategy<Value = String> {
    let chars = prop_oneof![any::<char>(), "[a-cA-C<&\" \r\n\t\u{0}]".prop_map(first)];
    prop::collection::vec(chars, min..6).prop_map(String::from_iter)
}

fn first(s: String) -> char {
    s.chars().next().unwrap()
}

fn settings() -> impl Strategy<Value = Vec<(String, String)>> {
    prop::collection::vec((text(1), text(0)), 0..12)
}

fn format() -> impl Strategy<Value = StorageFormat> {
    prop_oneof![
        Just(StorageFormat::Xml),
        Just(StorageFormat::Binary),
        Just(StorageFormat::CompressedBinary),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn b6_random_sets_round_trip(pairs in settings(), format in format(), ignore in any::<bool>()) {
        let file = temporary();
        let options = options(format).with_ignore_case_of_key_names(ignore);
        let first = open(file.file(), options.clone());
        for (key, value) in &pairs {
            first.properties().set_value(key, value);
        }
        // The last value of each key wins, under the case rule.
        let fold = |k: &str| if ignore { k.to_lowercase() } else { k.to_owned() };
        for (i, (key, value)) in pairs.iter().enumerate() {
            if !pairs[i + 1..].iter().any(|(k, _)| fold(k) == fold(key)) {
                let found = first.properties().value(&fold(key));
                prop_assert_eq!(found.as_ref(), Some(value));
            }
        }
        let keys: HashSet<_> = pairs.iter().map(|(k, _)| fold(k)).collect();
        prop_assert_eq!(first.properties().all_properties().len(), keys.len());

        first.save().unwrap();
        let again = open(file.file(), options);
        prop_assert!(again.is_valid_file());
        prop_assert_eq!(again.properties().all_properties(), first.properties().all_properties());
    }

    #[test]
    fn b6_damaged_files_never_panic(
        pairs in settings(),
        format in format(),
        at in any::<prop::sample::Index>(),
        flip in 1..=255u8,
    ) {
        let file = temporary();
        let first = open(file.file(), options(format));
        for (key, value) in &pairs {
            first.properties().set_value(key, value);
        }
        first.save().unwrap();
        let bytes = file.file().load_file_as_data().unwrap();
        let at = at.index(bytes.len());

        // Cutting an XML file inside its last line break loses nothing.
        let text_end = bytes.trim_ascii_end().len();
        file.file().replace_with_data(&bytes[..at]).unwrap();
        let cut = open(file.file(), options(format));
        let whole = format == StorageFormat::Xml && at >= text_end;
        prop_assert_eq!(cut.is_valid_file(), whole);
        prop_assert!(whole || cut.properties().all_properties().is_empty());

        let mut bytes = bytes;
        bytes[at] ^= flip;
        file.file().replace_with_data(&bytes).unwrap();
        let flipped = open(file.file(), options(format));
        if format == StorageFormat::Binary && flipped.is_valid_file() {
            // Whatever is accepted is what a save would write.
            flipped.save().unwrap();
            prop_assert_eq!(file.file().load_file_as_data().unwrap(), bytes);
        }
    }
}

#[test]
fn b6_threads_that_change_one_set_all_save_it() {
    let file = temporary();
    let settings = open(
        file.file(),
        options(StorageFormat::Binary).with_milliseconds_before_saving(0),
    );
    let start = Arc::new(Barrier::new(4));
    let threads: Vec<_> = (0..4)
        .map(|t| {
            let (set, start) = (settings.properties().clone(), start.clone());
            std::thread::spawn(move || {
                start.wait();
                for i in 0..25 {
                    set.set_value(&format!("{t}-{i}"), i);
                }
            })
        })
        .collect();
    threads.into_iter().for_each(|t| t.join().unwrap());
    assert!(!settings.needs_to_be_saved());
    let again = open(file.file(), options(StorageFormat::Binary));
    assert!(again.is_valid_file());
    let expected = settings.properties().all_properties();
    assert_eq!(expected.len(), 100);
    assert_eq!(again.properties().all_properties(), expected);
}

#[test]
fn b6_threads_with_their_own_files_never_mix_their_writes() {
    let file = temporary();
    let threads: Vec<_> = (0..4)
        .map(|t| {
            let file = file.file().clone();
            std::thread::spawn(move || {
                let options = options(StorageFormat::Xml).with_process_lock(true);
                let settings = open(&file, options);
                for round in 0..10 {
                    for key in 0..50 {
                        let value = format!("{t}-{round}");
                        settings.properties().set_value(&key.to_string(), value);
                    }
                    settings.save().unwrap();
                    settings.reload().unwrap();
                    let all = settings.properties().all_properties();
                    assert_eq!(all.len(), 50);
                    assert!(all.iter().all(|(_, v)| *v == all[0].1), "{all:?}");
                }
            })
        })
        .collect();
    threads.into_iter().for_each(|t| t.join().unwrap());
    let mut lock = file.file().file_name().to_owned();
    lock.push(".lock");
    file.file().sibling_file(lock).delete_file().unwrap();
}
