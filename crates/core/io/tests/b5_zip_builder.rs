//! B5: `ZipBuilder` output reads back with `ZipFile` and with an independent reader.

use std::collections::BTreeMap;
use std::io::{Read, Write};

use proptest::prelude::*;
use syrp_error::Diagnostic;
use syrp_io::{
    File, InputStream, MemoryInputStream, MemoryOutputStream, SpecialLocation, ZipBuilder, ZipFile,
};
use syrp_sys::Time;

fn build(items: &[(String, Vec<u8>, u32, Time)]) -> Vec<u8> {
    let mut b = ZipBuilder::new();
    for (name, data, level, time) in items {
        b.add_entry(
            Box::new(MemoryInputStream::from_vec(data.clone())),
            *level,
            name,
            *time,
        )
        .unwrap();
    }
    let mut out = MemoryOutputStream::new();
    b.write_to_stream(&mut out, None).unwrap();
    out.data().to_vec()
}

fn local(y: i32, mo0: i32, d: i32, h: i32, mi: i32, s: i32) -> Time {
    Time::from_components(y, mo0, d, h, mi, s, 0, true)
}

#[test]
fn b5_round_trips_names_bytes_and_times_at_two_second_resolution() {
    let t = local(2022, 2, 3, 4, 5, 7);
    let bytes = build(&[
        ("a.txt".into(), b"alpha".to_vec(), 6, t),
        ("dir/b.bin".into(), vec![0; 4000], 0, t),
        ("dir/ünï.txt".into(), b"utf8".to_vec(), 9, t),
        ("empty".into(), vec![], 6, t),
    ]);
    let zip = ZipFile::from_stream(Box::new(MemoryInputStream::from_vec(bytes))).unwrap();
    assert_eq!(zip.num_entries(), 4);
    let names: Vec<_> = (0..4).map(|i| zip.entry(i).unwrap().file_name()).collect();
    assert_eq!(names, ["a.txt", "dir/b.bin", "dir/ünï.txt", "empty"]);
    let got = zip.entry(0).unwrap().modification_time();
    assert!(got.to_millis() <= t.to_millis() && t.to_millis() - got.to_millis() <= 1000);
    assert_eq!(
        zip.create_stream_for_entry(0)
            .unwrap()
            .read_entire_stream_as_string()
            .unwrap(),
        "alpha"
    );
    let mut b = Vec::new();
    zip.create_stream_for_entry(1)
        .unwrap()
        .read_to_end(&mut b)
        .unwrap();
    assert_eq!(b, vec![0; 4000]);
    assert_eq!(zip.entry(3).unwrap().uncompressed_size(), 0);
}

#[test]
fn b5_level_zero_stores_and_higher_levels_shrink() {
    let data = vec![b'z'; 10_000];
    let t = Time::now();
    let stored = build(&[("s".into(), data.clone(), 0, t)]);
    let packed = build(&[("s".into(), data, 9, t)]);
    assert!(stored.len() > 10_000);
    assert!(packed.len() < 400);
}

#[test]
fn b5_unsafe_stored_paths_are_rejected_and_separators_cleaned() {
    let mut b = ZipBuilder::new();
    let t = Time::now();
    for bad in ["", "..", "a/../b", "/..", "C:/x"] {
        let err = b
            .add_entry(Box::new(MemoryInputStream::from_vec(vec![])), 1, bad, t)
            .unwrap_err();
        assert_eq!(err.code().as_str(), "SYRP-IO-0004", "{bad}");
    }
    b.add_entry(
        Box::new(MemoryInputStream::from_vec(vec![1])),
        1,
        "\\x\\y.txt",
        t,
    )
    .unwrap();
    let mut out = MemoryOutputStream::new();
    b.write_to_stream(&mut out, None).unwrap();
    let zip = ZipFile::from_stream(Box::new(MemoryInputStream::from_block(
        out.into_memory_block(),
    )))
    .unwrap();
    assert_eq!(zip.entry(0).unwrap().file_name(), "x/y.txt");
}

#[test]
fn b5_progress_reports_each_entry_ending_at_one() {
    let mut b = ZipBuilder::new();
    for i in 0..4 {
        b.add_entry(
            Box::new(MemoryInputStream::from_vec(vec![i])),
            6,
            &format!("f{i}"),
            Time::now(),
        )
        .unwrap();
    }
    let mut seen = Vec::new();
    b.write_to_stream(&mut MemoryOutputStream::new(), Some(&mut |p| seen.push(p)))
        .unwrap();
    assert_eq!(seen, [0.25, 0.5, 0.75, 1.0]);
}

#[test]
fn b5_empty_archive_is_valid() {
    let mut out = MemoryOutputStream::new();
    ZipBuilder::new().write_to_stream(&mut out, None).unwrap();
    let zip = ZipFile::from_stream(Box::new(MemoryInputStream::from_block(
        out.into_memory_block(),
    )))
    .unwrap();
    assert_eq!(zip.num_entries(), 0);
}

#[test]
fn b5_add_file_reads_the_file_and_its_time_and_extracts_back() {
    let dir = File::special_location(SpecialLocation::TempDirectory)
        .unwrap()
        .child_file(format!("syrp-b5-zip-{}", std::process::id()));
    dir.create_directory().unwrap();
    let file = dir.child_file("in.txt");
    file.replace_with_text("from a file").unwrap();
    let mut b = ZipBuilder::new();
    b.add_file(&file, 6, "stored/in.txt").unwrap();
    assert!(b.add_file(&dir.child_file("missing"), 6, "m").is_err());
    let mut out = MemoryOutputStream::new();
    b.write_to_stream(&mut out, None).unwrap();
    let zip = ZipFile::from_stream(Box::new(MemoryInputStream::from_block(
        out.into_memory_block(),
    )))
    .unwrap();
    zip.uncompress_to(
        &dir.child_file("out"),
        syrp_io::OverwriteFiles::Yes,
        syrp_io::FollowSymlinks::No,
    )
    .unwrap();
    assert_eq!(
        dir.child_file("out/stored/in.txt")
            .load_file_as_string()
            .unwrap(),
        "from a file"
    );
    let _ = dir.delete_recursively(false);
}

#[test]
fn b5_independent_reader_accepts_the_archive() {
    let t = local(2020, 5, 6, 7, 8, 10);
    let bytes = build(&[
        ("one.txt".into(), b"one".to_vec(), 6, t),
        (
            "d/two.bin".into(),
            (0..=255).cycle().take(5000).collect(),
            9,
            t,
        ),
        ("d/stored".into(), b"stored".to_vec(), 0, t),
    ]);
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
    assert_eq!(archive.len(), 3);
    let mut text = String::new();
    archive
        .by_name("one.txt")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    assert_eq!(text, "one");
    let mut two = Vec::new();
    archive
        .by_name("d/two.bin")
        .unwrap()
        .read_to_end(&mut two)
        .unwrap();
    assert_eq!(two, (0..=255u8).cycle().take(5000).collect::<Vec<_>>());
    // `unzip -t`, when the runner has it, also checks every CRC.
    if let Ok(dir) = File::special_location(SpecialLocation::TempDirectory) {
        let path = dir.child_file(format!("syrp-b5-unzip-{}.zip", std::process::id()));
        path.replace_with_data(&bytes).unwrap();
        if let Ok(out) = std::process::Command::new("unzip")
            .arg("-t")
            .arg(path.full_path_name())
            .output()
        {
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stdout)
            );
        }
        let _ = path.delete_file();
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn b5_random_trees_round_trip_through_both_readers(
        tree in proptest::collection::btree_map(
            "[a-z]{1,6}(/[a-z]{1,6}){0,2}",
            (proptest::collection::vec(any::<u8>(), 0..600), prop_oneof![Just(0u32), 1u32..=9]),
            0..8,
        ),
        secs in 0i64..4_000_000_000,
    ) {
        // Drop names that are a folder prefix of another name (a file cannot also be a folder).
        let names: Vec<_> = tree.keys().cloned().collect();
        let tree: BTreeMap<_, _> = tree.into_iter()
            .filter(|(k, _)| !names.iter().any(|n| n.starts_with(&format!("{k}/"))))
            .collect();
        let time = Time::from_millis(secs * 1000 + 631_152_000_000);
        let items: Vec<_> = tree.iter()
            .map(|(k, (d, l))| (k.clone(), d.clone(), *l, time))
            .collect();
        let bytes = build(&items);
        let zip = ZipFile::from_stream(Box::new(MemoryInputStream::from_vec(bytes.clone()))).unwrap();
        prop_assert_eq!(zip.num_entries(), items.len());
        let mut theirs = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
        for (i, (name, data, _, t)) in items.iter().enumerate() {
            let e = zip.entry(i).unwrap();
            prop_assert_eq!(e.file_name(), name.as_str());
            prop_assert_eq!(e.uncompressed_size(), data.len() as u64);
            let diff = t.to_millis() - e.modification_time().to_millis();
            prop_assert!((0..=2000).contains(&diff) || t.local().year() > 2107, "time diff {diff}");
            let mut got = Vec::new();
            zip.create_stream_for_entry(i).unwrap().read_to_end(&mut got).unwrap();
            prop_assert_eq!(&got, data);
            let mut other = Vec::new();
            theirs.by_name(name).unwrap().read_to_end(&mut other).unwrap();
            prop_assert_eq!(&other, data);
        }
        let _ = std::io::sink().flush();
    }
}
