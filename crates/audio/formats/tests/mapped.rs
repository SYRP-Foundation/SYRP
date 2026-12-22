//! B4: the memory-mapped reader.
#![cfg(all(feature = "wav", feature = "aiff", feature = "flac"))]

mod common;

use std::path::PathBuf;

use common::{encode, expected, read};
use proptest::prelude::*;
use syrp_error::Diagnostic;
use syrp_format_aiff::AiffAudioFormat;
use syrp_format_api::{AudioFormat, AudioReader};
use syrp_format_flac::FlacAudioFormat;
use syrp_format_wav::WavAudioFormat;
use syrp_formats::{FormatsError, MemoryMappedReader};

/// A file of its own for one test, removed at the end.
struct TempFile(PathBuf);

impl TempFile {
    fn new(name: &str, bytes: &[u8]) -> Self {
        let file = format!("syrp-formats-mapped-{name}-{}", std::process::id());
        let path = std::env::temp_dir().join(file);
        std::fs::write(&path, bytes).unwrap();
        Self(path)
    }

    fn open(&self, format: &dyn AudioFormat) -> Result<MemoryMappedReader, FormatsError> {
        // SAFETY: only this test knows the file, and it writes it before opening.
        unsafe { MemoryMappedReader::open(&self.0, format) }
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn b4_b6_reads_equal_a_stream_reader_for_every_format() {
    let formats: [&dyn AudioFormat; 3] = [
        &WavAudioFormat::new(),
        &AiffAudioFormat::new(),
        &FlacAudioFormat::new(),
    ];
    for format in formats {
        let bytes = encode(format, 2, 10_000);
        let file = TempFile::new(format.file_extensions()[0], &bytes);
        let mut mapped = file.open(format).unwrap();
        let mut stream = format
            .create_reader(Box::new(std::io::Cursor::new(bytes)))
            .unwrap();
        assert_eq!(mapped.spec(), stream.spec());
        assert_eq!(mapped.length(), stream.length());
        assert_eq!(mapped.metadata(), stream.metadata());
        mapped.map_entire_file();
        for (start, n) in [(0, 10_000), (9_000, 2_000), (-5, 10), (1234, 1)] {
            let got = read(&mut mapped, 2, start, n).unwrap();
            assert_eq!(got, read(&mut *stream, 2, start, n).unwrap());
            assert_eq!(got, expected(2, start, n, 10_000));
        }
    }
}

#[test]
fn b4_reading_outside_the_mapped_section_is_a_coded_error() {
    let format = WavAudioFormat::new();
    let file = TempFile::new("section", &encode(&format, 1, 1000));
    let mut r = file.open(&format).unwrap();
    assert_eq!(r.mapped_section(), 0..0);
    let not_mapped = |r: &mut MemoryMappedReader, start, n| {
        let e = read(r, 1, start, n).unwrap_err().to_string();
        assert!(e.contains("SYRP-FORMAT-0505"), "{e}");
    };
    not_mapped(&mut r, 0, 1);
    r.map_section(100..200);
    assert_eq!(r.mapped_section(), 100..200);
    assert_eq!(
        read(&mut r, 1, 100, 100).unwrap(),
        expected(1, 100, 100, 1000)
    );
    not_mapped(&mut r, 99, 2);
    not_mapped(&mut r, 150, 51);
    // Frames outside the file are silent whatever is mapped.
    assert_eq!(read(&mut r, 1, 1000, 5).unwrap(), [0.0; 5]);
    // The next section replaces the last one.
    r.map_section(500..600);
    not_mapped(&mut r, 150, 1);
}

#[test]
fn b4_touch_sample_needs_a_mapped_frame() {
    let format = WavAudioFormat::new();
    let file = TempFile::new("touch", &encode(&format, 2, 1000));
    let mut r = file.open(&format).unwrap();
    r.map_section(10..20);
    r.touch_sample(10).unwrap();
    r.touch_sample(19).unwrap();
    for frame in [0, 9, 20, u64::MAX] {
        let e = r.touch_sample(frame).unwrap_err().to_string();
        assert!(e.contains("SYRP-FORMAT-0505"), "{e}");
    }
}

#[test]
fn b4_failures_to_map_and_to_open_are_coded() {
    let wav = WavAudioFormat::new();
    let missing = TempFile(PathBuf::from("no/such/file.wav"));
    let e = missing.open(&wav).unwrap_err();
    assert_eq!(e.code().as_str(), "SYRP-FORMAT-0504");
    assert!(std::error::Error::source(&e).is_some());
    for (name, bytes) in [("empty", &b""[..]), ("text", b"not audio")] {
        let e = TempFile::new(name, bytes).open(&wav).unwrap_err();
        assert!(matches!(e, FormatsError::Format(_)));
        assert_eq!(e.code().as_str(), "SYRP-FORMAT-0002");
    }
    let catalogue = include_str!("../../../../errors/format.toml");
    for code in ["0504", "0505"] {
        assert!(catalogue.contains(&format!("code = \"SYRP-FORMAT-{code}\"")));
    }
}

proptest! {
    #[test]
    fn b4_sections_are_cut_to_the_file(a in 0_u64..2000, b in 0_u64..2000) {
        let format = WavAudioFormat::new();
        let file = TempFile::new("cut", &encode(&format, 1, 1000));
        let mut r = file.open(&format).unwrap();
        r.map_section(a..b);
        let want: Vec<u64> = (a..b.min(1000)).collect();
        prop_assert_eq!(r.mapped_section().collect::<Vec<_>>(), want);
    }
}
