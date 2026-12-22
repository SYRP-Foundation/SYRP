//! WP-1.1-04 B5: directory iteration, wildcards, filters and search paths.
use proptest::prelude::*;
use syrp_io::{
    File, FileFilter, FileKinds, FileSearchPath, IoError, RangedDirectoryIterator, SpecialLocation,
    WildcardFileFilter,
};

struct Temp(File);
impl Temp {
    /// A fresh directory holding these files. A name ending in `/` makes a directory.
    fn new(name: &str, entries: &[&str]) -> Result<Self, IoError> {
        let dir = File::special_location(SpecialLocation::TempDirectory)?
            .child_file(format!("syrp-b5-{name}-{}", std::process::id()));
        dir.create_directory()?;
        for entry in entries {
            let file = dir.child_file(entry);
            if entry.ends_with('/') {
                file.create_directory()?;
            } else {
                file.create()?;
            }
        }
        Ok(Self(dir))
    }
    fn find(&self, kinds: FileKinds, deep: bool, wild: &str) -> Result<Vec<String>, IoError> {
        Ok(names(&self.0, self.0.find_child_files(kinds, deep, wild)?))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = self.0.delete_recursively(false);
    }
}

/// Paths relative to `dir`, sorted, with `/` separators.
fn names(dir: &File, files: Vec<File>) -> Vec<String> {
    let relative = |f: &File| {
        f.relative_path_from(dir)
            .to_string_lossy()
            .replace('\\', "/")
    };
    let mut names: Vec<_> = files.iter().map(relative).collect();
    names.sort();
    names
}

#[test]
fn b5_kinds_recursion_and_wildcards() -> Result<(), IoError> {
    let t = Temp::new(
        "kinds",
        &[
            "a.wav",
            "b.aiff",
            "c.txt",
            "d.wav/e.wav",
            "d.wav/f/g.wav",
            "h/",
        ],
    )?;
    assert_eq!(
        t.find(FileKinds::FILES, false, "*.wav;*.aif?")?,
        ["a.wav", "b.aiff"]
    );
    assert_eq!(
        t.find(FileKinds::FILES, true, "*.wav")?,
        ["a.wav", "d.wav/e.wav", "d.wav/f/g.wav"]
    );
    assert_eq!(
        t.find(FileKinds::DIRECTORIES, true, "*")?,
        ["d.wav", "d.wav/f", "h"]
    );
    assert_eq!(t.find(FileKinds::ALL, false, "*.wav")?, ["a.wav", "d.wav"]);
    assert_eq!(t.0.number_of_child_files(FileKinds::ALL, "*")?, 5);
    assert_eq!(t.0.number_of_child_files(FileKinds::ALL, " ; ")?, 0);
    let missing =
        t.0.child_file("missing")
            .find_child_files(FileKinds::ALL, true, "*");
    assert!(missing.unwrap_err().to_string().contains("missing"));
    Ok(())
}

#[test]
fn b5_entries_describe_what_they_found() -> Result<(), IoError> {
    let t = Temp::new("entries", &["dir/"])?;
    let file = t.0.child_file("data");
    file.replace_with_data(b"12345")?;
    let stamp = syrp_sys::Time::from_millis(1_700_000_000_000);
    file.set_last_modification_time(stamp)?;
    let mut permissions = std::fs::metadata(&file)?.permissions();
    let writable = permissions.clone();
    permissions.set_readonly(true);
    std::fs::set_permissions(&file, permissions)?;
    let found: Result<Vec<_>, _> =
        RangedDirectoryIterator::new(&t.0, false, "*", FileKinds::ALL)?.collect();
    std::fs::set_permissions(&file, writable)?;
    let mut found = found?;
    found.sort_by_key(|e| e.file().clone());
    let [data, dir] = &found[..] else {
        panic!("expected two entries, found {found:?}")
    };
    assert_eq!(data.file(), &file);
    assert_eq!(
        (data.size(), data.is_directory(), data.is_read_only()),
        (5, false, true)
    );
    assert_eq!(
        data.modification_time().map(|t| t.to_millis()),
        Some(stamp.to_millis())
    );
    assert_eq!(
        data.creation_time().map(|t| t.to_millis()),
        file.creation_time().ok().map(|t| t.to_millis())
    );
    assert_eq!(
        (dir.size(), dir.is_directory(), dir.is_read_only()),
        (0, true, false)
    );
    Ok(())
}

#[test]
fn b5_hidden_entries_are_optional() -> Result<(), IoError> {
    let t = Temp::new("hidden", &["seen", ".secret/inner"])?;
    let visible = FileKinds {
        hidden: false,
        ..FileKinds::ALL
    };
    #[cfg(windows)]
    {
        let status = std::process::Command::new("attrib")
            .arg("+h")
            .arg(t.0.child_file(".secret").full_path_name())
            .status()?;
        assert!(status.success());
    }
    assert_eq!(t.find(visible, true, "*")?, ["seen"]);
    assert_eq!(
        t.find(FileKinds::ALL, true, "*")?,
        [".secret", ".secret/inner", "seen"]
    );
    let hidden: Vec<_> = RangedDirectoryIterator::new(&t.0, false, "*", FileKinds::DIRECTORIES)?
        .map(|e| e.map(|e| e.is_hidden()))
        .collect::<Result<_, _>>()?;
    assert_eq!(hidden, [true]);
    Ok(())
}

#[test]
fn b5_progress_rises_to_one() -> Result<(), IoError> {
    let t = Temp::new("progress", &["a", "b/c", "b/d/e", "b/d/f", "g/", "h/i"])?;
    let mut search = RangedDirectoryIterator::new(&t.0, true, "*", FileKinds::ALL)?;
    let mut last = search.estimated_progress();
    assert_eq!(last, 0.0);
    while let Some(entry) = search.next() {
        entry?;
        let now = search.estimated_progress();
        assert!((last..=1.0).contains(&now), "{last} then {now}");
        last = now;
    }
    assert_eq!(search.estimated_progress(), 1.0);
    let empty = RangedDirectoryIterator::new(&t.0.child_file("g"), true, "*", FileKinds::ALL)?;
    assert_eq!(empty.estimated_progress(), 1.0);
    Ok(())
}

#[cfg(unix)]
#[test]
fn b5_links_are_followed_only_on_request_and_never_loop() -> Result<(), IoError> {
    use std::os::unix::fs::symlink;
    let t = Temp::new("links", &["top/x/file", "outside/data"])?;
    let top = t.0.child_file("top");
    symlink("../..", top.child_file("x/up"))?;
    symlink("..", top.child_file("x/parent"))?;
    symlink("../outside", top.child_file("link"))?;
    symlink("nowhere", top.child_file("broken"))?;
    symlink("self", top.child_file("self"))?;
    let base = ["broken", "link", "self", "x", "x/file", "x/parent", "x/up"].map(String::from);
    assert_eq!(
        names(&top, top.find_child_files(FileKinds::ALL, true, "*")?),
        base
    );

    let followed = RangedDirectoryIterator::new(&top, true, "*", FileKinds::ALL)?
        .with_followed_links(true)
        .map(|e| e.map(|e| e.file().clone()))
        .collect::<Result<Vec<_>, _>>()?;
    let followed = names(&top, followed);
    for name in base
        .iter()
        .map(String::as_str)
        .chain(["link/data", "x/up/outside/data"])
    {
        assert!(
            followed.iter().any(|f| f == name),
            "{name} missing from {followed:?}"
        );
    }
    // `x/parent` is `top`, and `x/up/top` is `top` again: both are reported, neither entered.
    assert!(!followed.iter().any(|f| f.starts_with("x/parent/")));
    assert!(!followed.iter().any(|f| f.starts_with("x/up/top/")));
    Ok(())
}

#[cfg(unix)]
#[test]
fn b5_unreadable_directories_are_reported_and_passed() -> Result<(), IoError> {
    use std::os::unix::fs::PermissionsExt;
    let t = Temp::new("unreadable", &["locked/x", "open/y"])?;
    let locked = t.0.child_file("locked");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000))?;
    // Root can read it anyway.
    let expect_error = std::fs::read_dir(&locked).is_err();
    let (found, failed): (Vec<_>, Vec<_>) =
        RangedDirectoryIterator::new(&t.0, true, "*", FileKinds::FILES)?.partition(Result::is_ok);
    let whole = t.find(FileKinds::FILES, true, "*");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700))?;
    let found = found.into_iter().map(|e| e.map(|e| e.file().clone()));
    let found = names(&t.0, found.collect::<Result<_, _>>()?);
    assert!(found.contains(&"open/y".to_owned()));
    assert_eq!(failed.len(), usize::from(expect_error));
    assert_eq!(whole.is_err(), expect_error);
    Ok(())
}

#[test]
fn b5_wildcard_filter() -> Result<(), IoError> {
    let dir = File::current_working_directory()?;
    let filter = WildcardFileFilter::new(" *.wav ;*.aif?", "take*", "Audio");
    let ignores_case = !File::are_file_names_case_sensitive();
    for (name, file, directory) in [
        ("a.wav", true, false),
        ("A.WAV", ignores_case, false),
        ("a.aif", false, false),
        ("a.aifé", true, false),
        ("take 1", false, true),
        ("a.wave", false, false),
    ] {
        assert_eq!(
            filter.is_file_suitable(&dir.child_file(name)),
            file,
            "{name}"
        );
        assert_eq!(
            filter.is_directory_suitable(&dir.child_file(name)),
            directory,
            "{name}"
        );
    }
    assert_eq!((&filter as &dyn FileFilter).description(), "Audio");
    assert!(!WildcardFileFilter::new("", "", "").is_file_suitable(&dir.child_file("a")));
    Ok(())
}

/// The obvious exponential matcher.
fn reference(pattern: &[u8], name: &[u8]) -> bool {
    match (pattern.split_first(), name.split_first()) {
        (None, _) => name.is_empty(),
        (Some((b'*', rest)), _) => {
            reference(rest, name) || (!name.is_empty() && reference(pattern, &name[1..]))
        }
        (Some((&p, rest)), Some((&n, tail))) => (p == b'?' || p == n) && reference(rest, tail),
        (Some(_), None) => false,
    }
}

proptest! {
    #[test]
    fn b5_wildcards_match_the_reference(pattern in "[ab*?]{1,8}", name in "[ab]{1,10}") {
        let file = File::current_working_directory()?.child_file(&name);
        let filter = WildcardFileFilter::new(&pattern, "", "");
        prop_assert_eq!(
            filter.is_file_suitable(&file),
            reference(pattern.as_bytes(), name.as_bytes())
        );
    }

    #[test]
    fn b5_search_path_text_round_trips(names in prop::collection::vec("[a \";é]{1,6}", 0..5)) {
        let root = File::current_working_directory()?;
        let path: FileSearchPath = names.iter().map(|n| root.child_file(n)).collect();
        prop_assert_eq!(path.to_string().parse::<FileSearchPath>()?, path);
    }
}

#[test]
fn b5_search_path() -> Result<(), IoError> {
    let t = Temp::new(
        "path",
        &["a/one.txt", "a/sub/two.txt", "b/three.txt", "file"],
    )?;
    let dir = |name: &str| t.0.child_file(name);
    let text = format!(
        " {} ;; \"{}\" ;",
        dir("a/sub").full_path_name().display(),
        dir("a").full_path_name().display()
    );
    let mut path: FileSearchPath = text.parse()?;
    assert_eq!(path.directories(), [dir("a/sub"), dir("a")]);
    assert!("relative".parse::<FileSearchPath>().is_err());

    path.add(dir("missing"));
    path.add(dir("file"));
    path.insert(0, dir("b"));
    assert!(!path.add_if_not_already_there(dir("b")));
    path.add(dir("b"));
    let found = path.find_child_files(FileKinds::FILES, false, "*.txt")?;
    assert_eq!(
        names(&t.0, found),
        ["a/one.txt", "a/sub/two.txt", "b/three.txt", "b/three.txt"]
    );

    path.remove_nonexistent_paths()?;
    assert_eq!(
        path.directories(),
        [dir("b"), dir("a/sub"), dir("a"), dir("b")]
    );
    path.remove_redundant_paths();
    assert_eq!(path.directories(), [dir("b"), dir("a")]);
    assert!(path.is_file_in_path(&dir("a/sub/two.txt"), true));
    assert!(!path.is_file_in_path(&dir("a/sub/two.txt"), false));
    assert!(path.is_file_in_path(&dir("a/new"), false));
    assert!(!path.is_file_in_path(&dir("a"), true));
    assert_eq!(path.remove(0), Some(dir("b")));
    assert_eq!(path.remove(1), None);
    Ok(())
}
