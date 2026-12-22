//! WP-1.1-04 B7 and B8: memory-mapped files and OS errors.
use std::io::Read;
use std::ops::Range;
use syrp_error::Diagnostic;
use syrp_io::{
    File, FileInputStream, FileKinds, FileOutputStream, InputStream, IoError, IoErrorKind, MapMode,
    MemoryMappedFile, TemporaryFile, TemporaryFileOptions,
};

fn temporary(data: &[u8]) -> Result<TemporaryFile, IoError> {
    let file = TemporaryFile::new(".map", TemporaryFileOptions::default())?;
    file.file().replace_with_data(data)?;
    Ok(file)
}

fn open(
    file: &File,
    mode: MapMode,
    range: Option<Range<u64>>,
    exclusive: bool,
) -> Result<MemoryMappedFile, IoError> {
    // SAFETY: every test maps its own randomly named file, and changes it only through the
    // mapping while one is alive.
    unsafe { MemoryMappedFile::open(file, mode, range, exclusive) }
}

/// Long enough for several pages on every platform, and never repeating at a page's distance.
fn sample() -> Vec<u8> {
    (0..200_003u32).map(|i| (i % 251) as u8).collect()
}

#[test]
fn b7_mapped_bytes_equal_streamed_bytes() -> Result<(), IoError> {
    let file = temporary(&sample())?;
    for (range, expected) in [
        (None, 0..200_003),
        (Some(0..10), 0..10),
        (Some(1..2), 1..2),
        (Some(4095..4097), 4095..4097),
        (Some(65_537..150_001), 65_537..150_001),
        (Some(200_000..u64::MAX), 200_000..200_003),
        (Some(200_003..200_004), 200_003..200_003),
        (Some(u64::MAX - 1..u64::MAX), 200_003..200_003),
        #[expect(clippy::reversed_empty_ranges)]
        (Some(9..3), 9..9),
    ] {
        let map = open(file.file(), MapMode::ReadOnly, range, false)?;
        assert_eq!(map.range(), expected);
        let mut stream = FileInputStream::new(file.file())?;
        stream.set_position(expected.start)?;
        let mut streamed = vec![0; (expected.end - expected.start) as usize];
        stream.read_exact(&mut streamed)?;
        assert!(map.data() == streamed, "{expected:?}");
    }
    Ok(())
}

#[test]
fn b7_changes_persist_after_drop() -> Result<(), IoError> {
    let mut data = sample();
    let file = temporary(&data)?;
    let mut map = open(file.file(), MapMode::ReadWrite, Some(70_001..70_005), false)?;
    map.data_mut().unwrap().copy_from_slice(b"syrp");
    assert_eq!(map.data(), b"syrp");
    drop(map);
    data[70_001..70_005].copy_from_slice(b"syrp");
    assert!(file.file().load_file_as_data()? == data);

    let mut map = open(file.file(), MapMode::ReadOnly, None, false)?;
    assert!(map.data_mut().is_none());
    Ok(())
}

#[test]
fn b7_empty_file_maps_to_an_empty_slice() -> Result<(), IoError> {
    let file = temporary(b"")?;
    for range in [None, Some(0..5)] {
        let mut map = open(file.file(), MapMode::ReadOnly, range.clone(), false)?;
        assert_eq!((map.data(), map.range()), (&[][..], 0..0));
        assert!(map.data_mut().is_none());
        let mut map = open(file.file(), MapMode::ReadWrite, range, false)?;
        assert_eq!(map.data_mut(), Some(&mut [][..]));
    }
    Ok(())
}

#[test]
fn b7_exclusive_mappings_exclude_each_other() -> Result<(), IoError> {
    let file = temporary(b"abc")?;
    let first = open(file.file(), MapMode::ReadOnly, None, true)?;
    assert_eq!(first.data(), b"abc");
    let error = open(file.file(), MapMode::ReadOnly, None, true).unwrap_err();
    assert_eq!(error.kind(), IoErrorKind::Io);
    drop(first);
    open(file.file(), MapMode::ReadWrite, None, true)?;
    Ok(())
}

#[test]
fn b8_os_failures_name_the_path_and_code() -> Result<(), IoError> {
    let parent = temporary(b"")?;
    let missing = parent.file().sibling_file("syrp-b8-missing/child");
    let failures = [
        open(&missing, MapMode::ReadOnly, None, false).err(),
        FileInputStream::new(&missing).err(),
        FileOutputStream::new(&missing).err(),
        missing.size().err(),
        missing.load_file_as_data().err(),
        missing.replace_with_text("x").err(),
        missing.move_file_to(parent.file()).err(),
        missing.find_child_files(FileKinds::ALL, false, "*").err(),
        missing.set_as_current_working_directory().err(),
        TemporaryFile::with_files(parent.file().clone(), missing.clone())
            .overwrite_target_file_with_temporary()
            .err(),
    ];
    for (i, error) in failures.into_iter().enumerate() {
        let error = error.unwrap_or_else(|| panic!("operation {i} succeeded"));
        let text = error.to_string();
        assert_eq!(error.code().as_str(), "SYRP-IO-0003", "{i}: {text}");
        assert!(text.contains("syrp-b8-missing"), "{i}: {text}");
        assert!(text.contains("(os error "), "{i}: {text}");
    }
    Ok(())
}
