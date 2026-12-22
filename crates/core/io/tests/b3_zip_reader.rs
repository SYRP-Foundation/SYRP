//! B3: `ZipFile` reading.

mod zip_support;

use proptest::prelude::*;
use syrp_error::Diagnostic;
use syrp_io::{
    File, InputStream, IoErrorKind, MemoryInputStream, SpecialLocation, ZipBuilder, ZipFile,
};
use syrp_sys::Time;
use zip_support::{Raw, build};

fn open(bytes: Vec<u8>) -> ZipFile {
    ZipFile::from_stream(Box::new(MemoryInputStream::from_vec(bytes))).unwrap()
}

fn text(zip: &ZipFile, i: usize) -> String {
    zip.create_stream_for_entry(i)
        .unwrap()
        .read_entire_stream_as_string()
        .unwrap()
}

#[test]
fn b3_lists_entries_with_names_sizes_times_and_attributes() {
    let zip = open(build(
        &[
            Raw::stored("dir\\a.txt", b"hello"),
            Raw::symlink("link", "dir/a.txt"),
        ],
        false,
    ));
    assert_eq!(zip.num_entries(), 2);
    let a = zip.entry(0).unwrap();
    assert_eq!(a.file_name(), "dir/a.txt");
    assert_eq!(a.uncompressed_size(), 5);
    assert!(!a.is_symlink());
    assert_eq!(a.external_attributes(), 0o100_644 << 16);
    let t = a.modification_time().local();
    assert_eq!((t.year(), t.month(), t.day_of_month()), (2021, 5, 15));
    assert_eq!((t.hours(), t.minutes(), t.seconds()), (12, 30, 10));
    assert!(zip.entry(1).unwrap().is_symlink());
    assert!(zip.entry(2).is_none());
}

#[test]
fn b3_streams_stored_entries_and_reports_their_length() {
    let zip = open(build(&[Raw::stored("a", b"0123456789")], false));
    let mut s = zip.create_stream_for_entry(0).unwrap();
    assert_eq!(s.total_length(), Some(10));
    s.set_position(4).unwrap();
    assert_eq!(s.read_u8().unwrap(), b'4');
    s.set_position(1).unwrap();
    assert_eq!(s.read_u8().unwrap(), b'1');
}

#[test]
fn b3_index_of_file_name_is_case_sensitive_unless_asked() {
    let zip = open(build(
        &[Raw::stored("A.txt", b"1"), Raw::stored("a.txt", b"2")],
        false,
    ));
    assert_eq!(zip.index_of_file_name("a.txt", false), Some(1));
    assert_eq!(zip.index_of_file_name("A.TXT", false), None);
    assert_eq!(zip.index_of_file_name("A.TXT", true), Some(0));
    assert_eq!(
        zip.entry_by_name("a.txt", false).unwrap().file_name(),
        "a.txt"
    );
    assert!(zip.entry_by_name("b", true).is_none());
}

#[test]
fn b3_sort_entries_by_filename_reorders_indexes() {
    let mut zip = open(build(
        &[
            Raw::stored("b", b"B"),
            Raw::stored("c", b"C"),
            Raw::stored("a", b"A"),
        ],
        false,
    ));
    zip.sort_entries_by_filename();
    let names: Vec<_> = (0..3).map(|i| zip.entry(i).unwrap().file_name()).collect();
    assert_eq!(names, ["a", "b", "c"]);
    assert_eq!(text(&zip, 0), "A");
    assert_eq!(text(&zip, 2), "C");
}

#[test]
fn b3_zip64_archives_read_correctly() {
    let zip = open(build(
        &[Raw::stored("one", b"first"), Raw::stored("two", b"second")],
        true,
    ));
    assert_eq!(zip.num_entries(), 2);
    assert_eq!(zip.entry(1).unwrap().uncompressed_size(), 6);
    assert_eq!(text(&zip, 0), "first");
    assert_eq!(text(&zip, 1), "second");
}

#[test]
fn b3_other_methods_and_encryption_are_coded_unsupported() {
    let mut weird = Raw::stored("x", b"data");
    weird.method = 12;
    let mut secret = Raw::stored("y", b"data");
    secret.flags = 1;
    let zip = open(build(&[weird, secret], false));
    for i in 0..2 {
        let err = zip.create_stream_for_entry(i).err().unwrap();
        assert_eq!(err.kind(), IoErrorKind::Unsupported);
        assert_eq!(err.code().as_str(), "SYRP-IO-0006");
    }
    assert_eq!(
        zip.create_stream_for_entry(9).err().unwrap().kind(),
        IoErrorKind::InvalidData
    );
}

#[test]
fn b3_malformed_archives_are_invalid_data_never_panics() {
    let good = build(&[Raw::stored("a", b"hello")], false);
    for cut in 0..good.len() {
        let result =
            ZipFile::from_stream(Box::new(MemoryInputStream::from_vec(good[..cut].to_vec())));
        if let Ok(zip) = result {
            for i in 0..zip.num_entries() {
                let _ = zip.create_stream_for_entry(i);
            }
        }
    }
    let err = ZipFile::from_stream(Box::new(MemoryInputStream::from_vec(b"not a zip".to_vec())))
        .err()
        .unwrap();
    assert_eq!(err.code().as_str(), "SYRP-IO-0004");
}

#[test]
fn b3_opens_from_a_file_and_an_input_source() {
    let dir = File::special_location(SpecialLocation::TempDirectory)
        .unwrap()
        .child_file(format!("syrp-b3-{}.zip", std::process::id()));
    dir.replace_with_data(&build(&[Raw::stored("a", b"from disk")], false))
        .unwrap();
    let zip = ZipFile::from_file(&dir).unwrap();
    // Two entry streams over a file are independent.
    let (mut s1, mut s2) = (
        zip.create_stream_for_entry(0).unwrap(),
        zip.create_stream_for_entry(0).unwrap(),
    );
    assert_eq!(s1.read_u8().unwrap(), b'f');
    assert_eq!(s2.read_entire_stream_as_string().unwrap(), "from disk");
    let src = ZipFile::from_source(Box::new(syrp_io::FileInputSource::new(dir.clone()))).unwrap();
    assert_eq!(text(&src, 0), "from disk");
    let _ = dir.delete_file();
    assert!(ZipFile::from_file(&dir).is_err());
}

#[test]
fn b3_entry_streams_over_one_shared_stream_interleave_safely() {
    let zip = open(build(
        &[Raw::stored("a", b"AAAA"), Raw::stored("b", b"BBBB")],
        false,
    ));
    let mut a = zip.create_stream_for_entry(0).unwrap();
    let mut b = zip.create_stream_for_entry(1).unwrap();
    assert_eq!(a.read_u8().unwrap(), b'A');
    assert_eq!(b.read_u8().unwrap(), b'B');
    assert_eq!(a.read_entire_stream_as_string().unwrap(), "AAA");
    assert_eq!(b.read_entire_stream_as_string().unwrap(), "BBB");
}

#[test]
fn b3_reads_deflate_entries_and_seeks_back() {
    let mut builder = ZipBuilder::new();
    let data = b"deflate me ".repeat(300);
    builder
        .add_entry(
            Box::new(MemoryInputStream::from_vec(data.clone())),
            9,
            "d.txt",
            Time::now(),
        )
        .unwrap();
    let mut out = syrp_io::MemoryOutputStream::new();
    builder.write_to_stream(&mut out, None).unwrap();
    let zip = open(out.data().to_vec());
    let mut s = zip.create_stream_for_entry(0).unwrap();
    assert_eq!(s.total_length(), Some(data.len() as u64));
    s.set_position(100).unwrap();
    s.set_position(3).unwrap();
    assert_eq!(s.read_u8().unwrap(), data[3]);
}

proptest! {
    #[test]
    fn b3_random_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..300)) {
        let mut v = bytes;
        v.extend(b"PK\x05\x06");
        v.extend([0u8; 18]);
        if let Ok(zip) = ZipFile::from_stream(Box::new(MemoryInputStream::from_vec(v))) {
            for i in 0..zip.num_entries() {
                let _ = zip.create_stream_for_entry(i);
            }
        }
    }
}
