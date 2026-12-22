//! B1: the format manager.
#![cfg(all(feature = "wav", feature = "aiff", feature = "flac"))]

mod common;

use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{FailingStream, FakeReader, encode, expected, read};
use syrp_error::Diagnostic;
use syrp_format_aiff::AiffAudioFormat;
use syrp_format_api::{
    AudioFormat, AudioReader, AudioWriter, FormatError, ReadSeek, WriteSeek, WriterOptions,
};
use syrp_format_flac::FlacAudioFormat;
use syrp_format_wav::WavAudioFormat;
use syrp_formats::{AudioFormatManager, FormatsError, HEADER_PREFIX};

fn basic() -> AudioFormatManager {
    let mut m = AudioFormatManager::new();
    m.register_basic_formats();
    m
}

fn names(m: &AudioFormatManager) -> Vec<&str> {
    m.formats().iter().map(|f| f.name()).collect()
}

/// A format that recognises `magic` and opens a stream only if its first byte is still there.
struct Fake {
    name: &'static str,
    magic: &'static [u8],
    opens: bool,
    header_len: Arc<AtomicUsize>,
}

fn fake(name: &'static str, magic: &'static [u8], opens: bool) -> Box<Fake> {
    Box::new(Fake {
        name,
        magic,
        opens,
        header_len: Arc::default(),
    })
}

impl AudioFormat for Fake {
    fn name(&self) -> &str {
        self.name
    }
    fn file_extensions(&self) -> &[&str] {
        &["fake", "wav"]
    }
    fn sample_rates(&self) -> &[u32] {
        &[]
    }
    fn bit_depths(&self) -> &[u32] {
        &[16]
    }
    fn can_read(&self, header: &[u8]) -> bool {
        self.header_len.store(header.len(), Ordering::Relaxed);
        header.starts_with(self.magic)
    }
    fn create_reader(
        &self,
        mut input: Box<dyn ReadSeek>,
    ) -> Result<Box<dyn AudioReader>, FormatError> {
        let mut start = vec![0; self.magic.len()];
        input.read_exact(&mut start)?;
        assert_eq!(start, self.magic, "the stream was not rewound");
        if self.opens {
            Ok(Box::new(FakeReader::new(3, 10)))
        } else {
            Err(FormatError::invalid_data(format!("{} refuses", self.name)))
        }
    }
    fn create_writer(
        &self,
        _: Box<dyn WriteSeek>,
        _: &WriterOptions,
    ) -> Result<Box<dyn AudioWriter>, FormatError> {
        Err(FormatError::unsupported("writing"))
    }
}

/// A directory of its own for one test, removed at the end.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("syrp-formats-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn b1_basic_formats_are_wav_aiff_and_flac_with_wav_as_the_default() {
    let m = basic();
    assert_eq!(names(&m), ["WAV file", "AIFF file", "FLAC file"]);
    assert_eq!(m.default_format().unwrap().name(), "WAV file");
    let mut again = basic();
    again.register_basic_formats();
    assert_eq!(names(&again), names(&m));
}

#[test]
fn b1_default_format_is_the_chosen_one_else_the_first() {
    let mut m = AudioFormatManager::new();
    assert!(m.default_format().is_none());
    m.register_format(fake("one", b"1", true), false);
    m.register_format(fake("two", b"2", true), false);
    assert_eq!(m.default_format().unwrap().name(), "one");
    m.register_format(fake("three", b"3", true), true);
    m.register_format(fake("four", b"4", true), false);
    assert_eq!(m.default_format().unwrap().name(), "three");
    m.clear_formats();
    assert!(m.formats().is_empty() && m.default_format().is_none());
    m.register_format(fake("five", b"5", true), false);
    assert_eq!(m.default_format().unwrap().name(), "five");
}

#[test]
fn b1_registering_a_name_twice_replaces_the_format_in_place_syrp_choice() {
    let mut m = AudioFormatManager::new();
    m.register_format(fake("one", b"1", true), true);
    m.register_format(fake("two", b"2", true), false);
    let old = m.register_format(fake("one", b"!", true), false).unwrap();
    assert!(old.can_read(b"1"));
    assert_eq!(names(&m), ["one", "two"]);
    assert!(m.formats()[0].can_read(b"!"));
    assert_eq!(m.default_format().unwrap().name(), "one");
}

#[test]
fn b1_finds_a_format_by_extension_with_or_without_the_dot_in_any_case() {
    let m = basic();
    for (ext, name) in [
        ("wav", "WAV file"),
        (".wav", "WAV file"),
        ("WAV", "WAV file"),
        (".Aif", "AIFF file"),
        ("aifc", "AIFF file"),
        ("flac", "FLAC file"),
    ] {
        assert_eq!(m.find_format_for_extension(ext).unwrap().name(), name);
    }
    for ext in ["", ".", "..wav", "mp3", "wave"] {
        assert!(m.find_format_for_extension(ext).is_none(), "{ext:?}");
    }
}

#[test]
fn b1_wildcard_lists_every_extension_once() {
    let mut m = basic();
    m.register_format(fake("fake", b"f", true), false);
    assert_eq!(
        m.wildcard_for_all_formats(),
        "*.wav;*.bwf;*.aiff;*.aif;*.aifc;*.flac;*.fake"
    );
}

#[test]
fn b1_b6_content_decides_when_the_extension_lies_or_is_missing() {
    let m = basic();
    let dir = TempDir::new("sniff");
    let formats: [&dyn AudioFormat; 3] = [
        &WavAudioFormat::new(),
        &AiffAudioFormat::new(),
        &FlacAudioFormat::new(),
    ];
    for format in formats {
        let bytes = encode(format, 2, 5000);
        for file in ["a.wav", "a.aiff", "a.FLAC", "a.txt", "a"] {
            let path = dir.0.join(file);
            std::fs::write(&path, &bytes).unwrap();
            let mut r = m.create_reader_for_path(&path).unwrap().unwrap();
            assert_eq!((r.length(), r.spec().channel_count()), (5000, 2), "{file}");
            assert_eq!(
                read(&mut *r, 2, 4000, 1500).unwrap(),
                expected(2, 4000, 1500, 5000),
                "{} as {file}",
                format.name()
            );
        }
        let mut stream = Cursor::new(bytes);
        stream.set_position(77);
        let mut r = m.create_reader_for_stream(Box::new(stream)).unwrap();
        let r = r.as_mut().unwrap();
        assert_eq!(read(&mut **r, 2, 0, 50).unwrap(), expected(2, 0, 50, 5000));
    }
}

#[test]
fn b1_the_extension_goes_first_then_registration_order() {
    let mut m = AudioFormatManager::new();
    m.register_format(fake("decoy", b"RI", true), false);
    m.register_basic_formats();
    let wav = encode(&WavAudioFormat::new(), 2, 100);
    // Both recognise the content. "decoy" lists "wav" too, and is registered first.
    let r = m.create_reader_for_stream(Box::new(Cursor::new(wav.clone())));
    assert_eq!(r.unwrap().unwrap().length(), 10);
    let dir = TempDir::new("order");
    let path = dir.0.join("x.bwf"); // only the WAV format lists this one
    std::fs::write(&path, wav).unwrap();
    let r = m.create_reader_for_path(&path).unwrap().unwrap();
    assert_eq!(r.length(), 100);
}

#[test]
fn b1_a_format_that_refuses_leaves_the_stream_to_the_next_one() {
    let mut m = AudioFormatManager::new();
    m.register_format(fake("first", b"RIFF", false), false);
    m.register_format(fake("second", b"RI", false), false);
    let wav = encode(&WavAudioFormat::new(), 1, 100);
    let open =
        |m: &AudioFormatManager| m.create_reader_for_stream(Box::new(Cursor::new(wav.clone())));
    let e = open(&m).err().unwrap();
    assert_eq!(e.code().as_str(), "SYRP-FORMAT-0502");
    assert!(e.to_string().contains("first refuses"), "{e}");
    m.register_basic_formats();
    let mut r = open(&m).unwrap().unwrap();
    assert_eq!(read(&mut *r, 1, 0, 100).unwrap(), expected(1, 0, 100, 100));
}

#[test]
fn b1_unknown_content_is_none_and_damaged_content_is_an_error_syrp_choice() {
    let m = basic();
    for bytes in [&b""[..], b"x", &[0; 10_000]] {
        let r = m.create_reader_for_stream(Box::new(Cursor::new(bytes.to_vec())));
        assert!(r.unwrap().is_none());
    }
    let mut wav = encode(&WavAudioFormat::new(), 1, 100);
    wav.truncate(20);
    let e = m.create_reader_for_stream(Box::new(Cursor::new(wav)));
    assert!(matches!(e, Err(FormatsError::Unreadable { .. })));
}

#[test]
fn b1_io_failures_are_errors_with_catalogued_codes() {
    let m = basic();
    let catalogue = include_str!("../../../../errors/format.toml");
    let missing = m.create_reader_for_path("no/such/file.wav".as_ref());
    let wav = encode(&WavAudioFormat::new(), 1, 100);
    let failing = |fail_from| {
        m.create_reader_for_stream(Box::new(FailingStream {
            inner: Cursor::new([&wav[..], &[0; HEADER_PREFIX]].concat()),
            fail_from,
        }))
    };
    for (result, code) in [
        (missing, "SYRP-FORMAT-0500"),
        (failing(0), "SYRP-FORMAT-0501"),
        (failing(30), "SYRP-FORMAT-0501"),
    ] {
        let e = result.err().unwrap();
        assert_eq!(e.code().as_str(), code);
        assert!(std::error::Error::source(&e).is_some());
    }
    for n in 500..=502 {
        assert!(catalogue.contains(&format!("code = \"SYRP-FORMAT-0{n}\"")));
    }
}

#[test]
fn b1_formats_see_the_documented_header_prefix() {
    let mut m = AudioFormatManager::new();
    let f = fake("one", b"1", true);
    let seen = Arc::clone(&f.header_len);
    m.register_format(f, false);
    for (len, shown) in [(10_000, HEADER_PREFIX), (100, 100), (0, 0)] {
        let r = m.create_reader_for_stream(Box::new(Cursor::new(vec![0; len])));
        assert!(r.unwrap().is_none());
        assert_eq!(seen.load(Ordering::Relaxed), shown);
    }
}
