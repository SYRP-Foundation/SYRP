//! WP-1.1-17 B2: Unix permission bits survive building and extraction.
#![cfg(unix)]

mod zip_support;

use std::os::unix::fs::PermissionsExt;

use syrp_io::{
    File, FollowSymlinks, MemoryInputStream, MemoryOutputStream, OverwriteFiles, SpecialLocation,
    ZipBuilder, ZipFile,
};
use zip_support::{Raw, build};

struct Temp(File);
impl Temp {
    fn new(name: &str) -> Self {
        let dir = File::special_location(SpecialLocation::TempDirectory)
            .unwrap()
            .child_file(format!("syrp-perm-{name}-{}", std::process::id()));
        let _ = dir.delete_recursively(false);
        dir.create_directory().unwrap();
        Self(dir)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = self.0.delete_recursively(false);
    }
}

fn open(bytes: Vec<u8>) -> ZipFile {
    ZipFile::from_stream(Box::new(MemoryInputStream::from_vec(bytes))).unwrap()
}

fn mode(file: &File) -> u32 {
    std::fs::metadata(file).unwrap().permissions().mode() & 0o7777
}

fn extract(zip: &ZipFile, dir: &File) {
    zip.uncompress_to(dir, OverwriteFiles::Yes, FollowSymlinks::No)
        .unwrap();
}

fn round_trip(store: bool) -> (ZipFile, Temp) {
    let t = Temp::new(if store { "on" } else { "off" });
    let script = t.0.child_file("run.sh");
    script.replace_with_text("#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o751)).unwrap();
    let mut b = ZipBuilder::new();
    b.add_file(&script, 9, "run.sh").unwrap();
    b.store_permissions(store);
    let mut out = MemoryOutputStream::new();
    b.write_to_stream(&mut out, None).unwrap();
    let zip = open(out.into_memory_block().to_vec());
    extract(&zip, &t.0.child_file("out"));
    (zip, t)
}

#[test]
fn b2_executable_bit_survives_a_round_trip() {
    let (zip, t) = round_trip(true);
    assert_eq!(zip.entry(0).unwrap().external_attributes() >> 16, 0o100_751);
    assert_eq!(mode(&t.0.child_file("out/run.sh")), 0o751);
}

#[test]
fn b2_store_permissions_off_records_the_plain_mode() {
    let (zip, t) = round_trip(false);
    assert_eq!(zip.entry(0).unwrap().external_attributes() >> 16, 0o100_644);
    assert_eq!(mode(&t.0.child_file("out/run.sh")), 0o644);
}

#[test]
fn b2_set_uid_set_gid_and_sticky_are_not_applied() {
    let t = Temp::new("suid");
    let zip = open(build(
        &[Raw {
            attrs: 0o107_755 << 16,
            ..Raw::stored("tool", b"x")
        }],
        false,
    ));
    extract(&zip, &t.0);
    assert_eq!(mode(&t.0.child_file("tool")), 0o755);
}

#[test]
fn b2_entries_without_a_unix_mode_get_new_file_permissions() {
    let t = Temp::new("nomode");
    let plain = t.0.child_file("plain");
    plain.replace_with_text("x").unwrap();
    let zip = open(build(
        &[
            Raw {
                made_by: 0x0014,
                attrs: 0o100_700 << 16,
                ..Raw::stored("dos", b"x")
            },
            Raw {
                attrs: 0,
                ..Raw::stored("zero", b"x")
            },
            Raw::symlink("link", "plain"),
        ],
        false,
    ));
    extract(&zip, &t.0);
    for name in ["dos", "zero", "link"] {
        assert_eq!(mode(&t.0.child_file(name)), mode(&plain), "{name}");
    }
}

#[test]
fn b2_read_only_entry_is_extracted_twice() {
    let t = Temp::new("readonly");
    let zip = open(build(
        &[Raw {
            attrs: 0o100_444 << 16,
            ..Raw::stored("ro", b"x")
        }],
        false,
    ));
    extract(&zip, &t.0);
    extract(&zip, &t.0);
    assert_eq!(mode(&t.0.child_file("ro")), 0o444);
}
