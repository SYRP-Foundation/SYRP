//! WP-1.1-17 B1: entry streams check the stored CRC-32.

mod zip_support;

use std::io::Read;

use syrp_error::Diagnostic;
use syrp_io::{
    File, FollowSymlinks, InputStream, IoError, IoErrorKind, MemoryInputStream, MemoryOutputStream,
    OverwriteFiles, SpecialLocation, ZipBuilder, ZipFile,
};
use zip_support::{Raw, build};

const DATA: &[u8] = b"some bytes worth protecting";

struct Temp(File);
impl Temp {
    fn new(name: &str) -> Self {
        let dir = File::special_location(SpecialLocation::TempDirectory)
            .unwrap()
            .child_file(format!("syrp-crc-{name}-{}", std::process::id()));
        let _ = dir.delete_recursively(false);
        dir.create_directory().unwrap();
        Self(dir)
    }
    fn names(&self) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(&self.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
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

/// A stored single-entry archive with one bit of the central CRC flipped.
fn bad_crc(name: &str, data: &[u8]) -> Vec<u8> {
    let mut bytes = build(&[Raw::stored(name, data)], false);
    let central = bytes
        .windows(4)
        .position(|w| w == [0x50, 0x4b, 0x01, 0x02])
        .unwrap();
    bytes[central + 16] ^= 1;
    bytes
}

fn deflated(data: &[u8]) -> Vec<u8> {
    let mut b = ZipBuilder::new();
    b.add_entry(
        Box::new(MemoryInputStream::from_vec(data.to_vec())),
        6,
        "d.bin",
        syrp_sys::Time::now(),
    )
    .unwrap();
    let mut out = MemoryOutputStream::new();
    b.write_to_stream(&mut out, None).unwrap();
    out.into_memory_block().to_vec()
}

fn read_all(zip: &ZipFile) -> Result<Vec<u8>, IoError> {
    let mut v = Vec::new();
    zip.create_stream_for_entry(0)?.read_to_end(&mut v)?;
    Ok(v)
}

fn assert_mismatch(e: &IoError) {
    assert_eq!(e.kind(), IoErrorKind::ChecksumMismatch);
    assert_eq!(e.code().as_str(), "SYRP-IO-0007");
}

#[test]
fn b1_flipped_crc_bit_fails_at_end() {
    let zip = open(bad_crc("a.txt", DATA));
    let mut s = zip.create_stream_for_entry(0).unwrap();
    let mut buf = vec![0; DATA.len()];
    s.read_exact(&mut buf).unwrap();
    assert_eq!(buf, DATA);
    // The end-of-stream read fails, and keeps failing.
    for _ in 0..2 {
        assert_mismatch(&IoError::from(s.read(&mut [0]).unwrap_err()));
    }
}

#[test]
fn b1_altered_data_byte_fails() {
    let mut bytes = build(&[Raw::stored("a.txt", DATA)], false);
    bytes[30 + "a.txt".len() + 3] ^= 0x20;
    assert_mismatch(&read_all(&open(bytes)).unwrap_err());
}

#[test]
fn b1_altered_deflate_crc_fails() {
    let data: Vec<u8> = (0..40_000u32).map(|i| (i % 251) as u8).collect();
    let mut bytes = deflated(&data);
    assert_eq!(read_all(&open(bytes.clone())).unwrap(), data);
    let central = bytes
        .windows(4)
        .rposition(|w| w == [0x50, 0x4b, 0x01, 0x02])
        .unwrap();
    bytes[central + 16] ^= 1;
    assert_mismatch(&read_all(&open(bytes)).unwrap_err());
}

#[test]
fn b1_valid_zip64_archive_passes() {
    let zip = open(build(&[Raw::stored("a.txt", DATA)], true));
    assert_eq!(read_all(&zip).unwrap(), DATA);
}

#[test]
fn b1_stopping_early_reports_nothing() {
    let zip = open(bad_crc("a.txt", DATA));
    let mut s = zip.create_stream_for_entry(0).unwrap();
    s.read_exact(&mut [0; 5]).unwrap();
}

#[test]
fn b1_seeking_still_checks_the_whole_entry() {
    let data: Vec<u8> = (0..40_000u32).map(|i| (i % 253) as u8).collect();
    for bytes in [
        build(&[Raw::stored("d.bin", &data)], false),
        deflated(&data),
    ] {
        let zip = open(bytes);
        let mut s = zip.create_stream_for_entry(0).unwrap();
        let mut head = [0; 100];
        s.read_exact(&mut head).unwrap();
        s.set_position(30_000).unwrap();
        s.read_exact(&mut head).unwrap();
        s.set_position(50).unwrap();
        s.read_exact(&mut head).unwrap();
        assert_eq!(head[..], data[50..150]);
        s.set_position(39_000).unwrap();
        let mut rest = Vec::new();
        s.read_to_end(&mut rest).unwrap();
        assert_eq!(rest, data[39_000..]);
    }
    let zip = open(bad_crc("a.txt", DATA));
    let mut s = zip.create_stream_for_entry(0).unwrap();
    s.set_position(10).unwrap();
    let e = s.read_to_end(&mut Vec::new()).unwrap_err();
    assert_mismatch(&IoError::from(e));
}

#[test]
fn b1_failed_extraction_removes_the_partial_file() {
    let t = Temp::new("partial");
    let zip = open(bad_crc("a.txt", DATA));
    let e = zip
        .uncompress_to(&t.0, OverwriteFiles::Yes, FollowSymlinks::No)
        .unwrap_err();
    assert_mismatch(&e);
    assert!(t.names().is_empty(), "{:?}", t.names());
}

#[test]
fn b1_failed_extraction_keeps_the_file_it_would_replace() {
    let t = Temp::new("keep");
    t.0.child_file("a.txt").replace_with_text("old").unwrap();
    let zip = open(bad_crc("a.txt", DATA));
    let e = zip
        .uncompress_entry(0, &t.0, OverwriteFiles::Yes, FollowSymlinks::No)
        .unwrap_err();
    assert_mismatch(&e);
    assert_eq!(t.names(), ["a.txt"]);
    assert_eq!(
        t.0.child_file("a.txt").load_file_as_string().unwrap(),
        "old"
    );
}
