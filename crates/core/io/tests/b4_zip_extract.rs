//! B4: extraction never writes outside the target directory.

mod zip_support;

use syrp_error::Diagnostic;
use syrp_io::{File, FollowSymlinks, MemoryInputStream, OverwriteFiles, SpecialLocation, ZipFile};
use zip_support::{Raw, build};

struct Temp(File);
impl Temp {
    fn new(name: &str) -> Self {
        let dir = File::special_location(SpecialLocation::TempDirectory)
            .unwrap()
            .child_file(format!("syrp-b4-{name}-{}", std::process::id()));
        let _ = dir.delete_recursively(false);
        dir.create_directory().unwrap();
        Self(dir)
    }
    /// The folder to extract into: one level below, so an escape would land in `self.0`.
    fn target(&self) -> File {
        let t = self.0.child_file("target");
        t.create_directory().unwrap();
        t
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = self.0.delete_recursively(false);
    }
}

fn zip(entries: &[Raw<'_>]) -> ZipFile {
    ZipFile::from_stream(Box::new(MemoryInputStream::from_vec(build(entries, false)))).unwrap()
}

const NO: FollowSymlinks = FollowSymlinks::No;

#[test]
fn b4_extracts_files_and_folders() {
    let t = Temp::new("basic");
    let z = zip(&[
        Raw::stored("top.txt", b"top"),
        Raw::stored("sub/deep/leaf.txt", b"leaf"),
        Raw::stored("empty/", b""),
    ]);
    z.uncompress_to(&t.target(), OverwriteFiles::Yes, NO)
        .unwrap();
    let root = t.target();
    assert_eq!(
        root.child_file("top.txt").load_file_as_string().unwrap(),
        "top"
    );
    assert_eq!(
        root.child_file("sub/deep/leaf.txt")
            .load_file_as_string()
            .unwrap(),
        "leaf"
    );
    assert!(root.child_file("empty").is_directory().unwrap());
}

#[test]
fn b4_restores_the_modification_time_to_dos_resolution() {
    let t = Temp::new("time");
    let z = zip(&[Raw::stored("a.txt", b"x")]);
    z.uncompress_entry(0, &t.target(), OverwriteFiles::Yes, NO)
        .unwrap();
    let got = t
        .target()
        .child_file("a.txt")
        .last_modification_time()
        .unwrap();
    let want = z.entry(0).unwrap().modification_time();
    assert!((got.to_millis() - want.to_millis()).abs() < 2000);
}

#[test]
fn b4_zip_slip_names_are_rejected_and_nothing_escapes() {
    for name in [
        "../evil.txt",
        "a/../../evil.txt",
        "..",
        "/abs/evil.txt",
        "C:/evil.txt",
        "a/b/../../../evil.txt",
    ] {
        let t = Temp::new("slip");
        let z = zip(&[Raw::stored(name, b"evil")]);
        let err = z
            .uncompress_to(&t.target(), OverwriteFiles::Yes, NO)
            .unwrap_err();
        assert_eq!(err.code().as_str(), "SYRP-IO-0004", "{name}");
        // Nothing was written anywhere under the temp root.
        assert!(!t.0.child_file("evil.txt").exists().unwrap(), "{name}");
        assert!(
            !t.target().child_file("evil.txt").exists().unwrap(),
            "{name}"
        );
    }
}

#[test]
fn b4_inner_dotdot_that_stays_inside_is_still_rejected() {
    let t = Temp::new("inner");
    let z = zip(&[Raw::stored("a/../b.txt", b"x")]);
    assert!(
        z.uncompress_to(&t.target(), OverwriteFiles::Yes, NO)
            .is_err()
    );
}

#[test]
fn b4_overwrite_no_leaves_existing_files_and_yes_replaces_them() {
    let t = Temp::new("overwrite");
    let target = t.target();
    target.child_file("a.txt").replace_with_text("old").unwrap();
    let z = zip(&[Raw::stored("a.txt", b"new"), Raw::stored("b.txt", b"b")]);
    z.uncompress_to(&target, OverwriteFiles::No, NO).unwrap();
    assert_eq!(
        target.child_file("a.txt").load_file_as_string().unwrap(),
        "old"
    );
    assert_eq!(
        target.child_file("b.txt").load_file_as_string().unwrap(),
        "b"
    );
    z.uncompress_to(&target, OverwriteFiles::Yes, NO).unwrap();
    assert_eq!(
        target.child_file("a.txt").load_file_as_string().unwrap(),
        "new"
    );
}

#[test]
fn b4_symlink_entries_become_regular_files_unless_asked_and_on_unix() {
    let t = Temp::new("link-plain");
    let z = zip(&[
        Raw::stored("real.txt", b"data"),
        Raw::symlink("link", "real.txt"),
    ]);
    z.uncompress_to(&t.target(), OverwriteFiles::Yes, NO)
        .unwrap();
    let link = t.target().child_file("link");
    assert!(!link.is_symbolic_link().unwrap());
    assert_eq!(link.load_file_as_string().unwrap(), "real.txt");
}

#[cfg(unix)]
#[test]
fn b4_symlink_entries_are_real_links_with_follow_symlinks_on_unix() {
    let t = Temp::new("link-real");
    let z = zip(&[
        Raw::stored("real.txt", b"data"),
        Raw::symlink("link", "real.txt"),
    ]);
    z.uncompress_to(&t.target(), OverwriteFiles::Yes, FollowSymlinks::Yes)
        .unwrap();
    let link = t.target().child_file("link");
    assert!(link.is_symbolic_link().unwrap());
    assert_eq!(link.load_file_as_string().unwrap(), "data");
}

#[cfg(unix)]
#[test]
fn b4_a_planted_symlink_cannot_redirect_later_entries_outside() {
    let t = Temp::new("link-escape");
    let outside = t.0.child_file("outside");
    outside.create_directory().unwrap();
    let z = zip(&[
        Raw::symlink("out", outside.full_path_name().to_str().unwrap()),
        Raw::stored("out/pwned.txt", b"evil"),
    ]);
    let err = z
        .uncompress_to(&t.target(), OverwriteFiles::Yes, FollowSymlinks::Yes)
        .unwrap_err();
    assert_eq!(err.code().as_str(), "SYRP-IO-0004");
    assert!(!outside.child_file("pwned.txt").exists().unwrap());
}

#[test]
fn b4_a_bad_entry_index_is_an_error() {
    let t = Temp::new("index");
    let z = zip(&[Raw::stored("a", b"x")]);
    assert!(
        z.uncompress_entry(5, &t.target(), OverwriteFiles::Yes, NO)
            .is_err()
    );
}
