//! B2: `GzipDecompressorInputStream` reads zlib, gzip and raw deflate, with seeking.

use std::io::Read;

use proptest::prelude::*;
use std::io::Write;
use syrp_error::Diagnostic;
use syrp_io::{
    GzipCompressorOutputStream, GzipDecompressorInputStream, GzipFormat, InputStream, IoErrorKind,
    MemoryInputStream, MemoryOutputStream, StdInputStream,
};

// Fixtures in tests/data, made outside this crate:
//   sample.gz   `gzip -9 -n`, SHA-256 4ac8c3117e63347ca77fbc4071d89cc0d64a69403722e76ab1d931e03c7fe835
//   sample.zlib Python `zlib.compress(data, 9)`, SHA-256 2a5cb84877fc68df21d6e03b1a837e2c85350a7ee9dc8df5a824434f041e7222
// Both hold the sample text below (not committed, to avoid line-ending conversion).
const GZ: &[u8] = include_bytes!("data/sample.gz");
const ZLIB: &[u8] = include_bytes!("data/sample.zlib");

fn sample() -> Vec<u8> {
    let mut v = b"The quick brown fox jumps over the lazy dog. ".repeat(40);
    v.extend(0..=255u8);
    v
}

fn compress(data: &[u8], level: Option<u32>, format: GzipFormat) -> Vec<u8> {
    let mut out =
        GzipCompressorOutputStream::with_options(MemoryOutputStream::new(), level, format);
    out.write_all(data).unwrap();
    out.finish().unwrap().data().to_vec()
}

fn read_all(format: GzipFormat, packed: &[u8]) -> Result<Vec<u8>, syrp_io::IoError> {
    let mut s = GzipDecompressorInputStream::new(MemoryInputStream::new(packed), format);
    let mut v = Vec::new();
    s.read_to_end(&mut v)?;
    Ok(v)
}

#[test]
fn b2_reads_a_gzip_fixture_made_by_the_gzip_tool() {
    assert_eq!(read_all(GzipFormat::Gzip, GZ).unwrap(), sample());
}

#[test]
fn b2_reads_a_zlib_fixture_made_by_another_language() {
    assert_eq!(read_all(GzipFormat::Zlib, ZLIB).unwrap(), sample());
}

#[test]
fn b2_auto_detect_picks_gzip_or_zlib() {
    let g = GzipDecompressorInputStream::auto_detect(MemoryInputStream::new(GZ)).unwrap();
    assert_eq!(g.format(), GzipFormat::Gzip);
    let mut z = GzipDecompressorInputStream::auto_detect(MemoryInputStream::new(ZLIB)).unwrap();
    assert_eq!(z.format(), GzipFormat::Zlib);
    let mut v = Vec::new();
    z.read_to_end(&mut v).unwrap();
    assert_eq!(v, sample());
}

#[test]
fn b2_auto_detect_rejects_other_headers_with_a_coded_error() {
    for bytes in [&b""[..], b"a", b"plain text"] {
        let err = GzipDecompressorInputStream::auto_detect(MemoryInputStream::new(bytes))
            .err()
            .unwrap();
        assert_eq!(err.kind(), IoErrorKind::InvalidData);
        assert_eq!(err.code().as_str(), "SYRP-IO-0004");
    }
}

#[test]
fn b2_total_length_is_none_unless_declared() {
    let mut s = GzipDecompressorInputStream::new(MemoryInputStream::new(ZLIB), GzipFormat::Zlib);
    assert_eq!(s.total_length(), None);
    let mut s = s.with_uncompressed_length(2056);
    assert_eq!(s.total_length(), Some(2056));
}

#[test]
fn b2_position_tracks_decoded_bytes_and_exhaustion() {
    let mut s = GzipDecompressorInputStream::new(MemoryInputStream::new(GZ), GzipFormat::Gzip);
    assert!(!s.is_exhausted());
    s.skip_next_bytes(10).unwrap();
    assert_eq!(s.position(), 10);
    let mut v = Vec::new();
    s.read_to_end(&mut v).unwrap();
    assert_eq!(s.position(), sample().len() as u64);
    assert!(s.is_exhausted());
}

#[test]
fn b2_set_position_forward_skips_and_backward_restarts() {
    let data = sample();
    let mut s = GzipDecompressorInputStream::new(MemoryInputStream::new(GZ), GzipFormat::Gzip);
    s.set_position(500).unwrap();
    assert_eq!(s.read_u8().unwrap(), data[500]);
    s.set_position(3).unwrap();
    assert_eq!(s.position(), 3);
    assert_eq!(s.read_u8().unwrap(), data[3]);
    s.set_position(0).unwrap();
    let mut v = Vec::new();
    s.read_to_end(&mut v).unwrap();
    assert_eq!(v, data);
}

#[test]
fn b2_backward_seek_after_auto_detect_replays_the_header() {
    let mut s = GzipDecompressorInputStream::auto_detect(MemoryInputStream::new(ZLIB)).unwrap();
    s.set_position(100).unwrap();
    s.set_position(0).unwrap();
    assert_eq!(s.read_u8().unwrap(), b'T');
}

#[test]
fn b2_forward_seek_past_the_end_clips_to_the_end() {
    let mut s = GzipDecompressorInputStream::new(MemoryInputStream::new(GZ), GzipFormat::Gzip);
    s.set_position(1_000_000).unwrap();
    assert_eq!(s.position(), sample().len() as u64);
    assert!(s.is_exhausted());
}

/// A source that reads but cannot seek, even to where it started.
struct NoSeek(MemoryInputStream<'static>);
impl Read for NoSeek {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(b)
    }
}
impl InputStream for NoSeek {
    fn total_length(&mut self) -> Option<u64> {
        None
    }
    fn position(&self) -> u64 {
        0
    }
    fn set_position(&mut self, _: u64) -> Result<(), syrp_io::IoError> {
        Err(syrp_io::IoError::new(IoErrorKind::Unsupported))
    }
}

#[test]
fn b2_backward_seek_on_a_source_that_cannot_seek_is_a_coded_error() {
    let mut s =
        GzipDecompressorInputStream::new(NoSeek(MemoryInputStream::new(GZ)), GzipFormat::Gzip);
    s.set_position(20).unwrap();
    let err = s.set_position(5).unwrap_err();
    assert_eq!(err.code().as_str(), "SYRP-IO-0006");
    // Unchanged and still readable.
    assert_eq!(s.position(), 20);
    assert_eq!(s.read_u8().unwrap(), sample()[20]);
}

#[test]
fn b2_truncated_and_corrupt_data_is_invalid_data() {
    for (format, packed) in [(GzipFormat::Gzip, GZ), (GzipFormat::Zlib, ZLIB)] {
        let err = read_all(format, &packed[..packed.len() - 6]).unwrap_err();
        assert_eq!(err.kind(), IoErrorKind::InvalidData, "{format:?} truncated");
        let mut bad = packed.to_vec();
        let mid = bad.len() / 2;
        bad[mid] ^= 0xff;
        let err = read_all(format, &bad).unwrap_err();
        assert_eq!(err.kind(), IoErrorKind::InvalidData, "{format:?} flipped");
    }
}

#[test]
fn b2_gzip_with_several_members_reads_as_one_stream() {
    let mut two = compress(b"one ", None, GzipFormat::Gzip);
    two.extend(compress(b"two", None, GzipFormat::Gzip));
    assert_eq!(read_all(GzipFormat::Gzip, &two).unwrap(), b"one two");
}

#[test]
fn b2_into_inner_returns_the_source() {
    let s = GzipDecompressorInputStream::new(
        StdInputStream::new(std::io::Cursor::new(GZ)).unwrap(),
        GzipFormat::Gzip,
    );
    assert_eq!(s.into_inner().total_length(), Some(GZ.len() as u64));
}

proptest! {
    #[test]
    fn b2_round_trip_every_format_and_level(
        data in proptest::collection::vec(any::<u8>(), 0..4096),
        level in proptest::option::of(0u32..=9),
        fmt in 0usize..3,
    ) {
        let format = [GzipFormat::Zlib, GzipFormat::Gzip, GzipFormat::Deflate][fmt];
        let packed = compress(&data, level, format);
        prop_assert_eq!(read_all(format, &packed).unwrap(), data.clone());
        if format != GzipFormat::Deflate {
            let mut s = GzipDecompressorInputStream::auto_detect(MemoryInputStream::new(&packed)).unwrap();
            let mut v = Vec::new();
            s.read_to_end(&mut v).unwrap();
            prop_assert_eq!(v, data);
        }
    }

    #[test]
    fn b2_flipped_bytes_give_an_error_or_data_never_a_panic(
        data in proptest::collection::vec(any::<u8>(), 0..1024),
        fmt in 0usize..3,
        flips in proptest::collection::vec((any::<usize>(), 1u8..=255), 1..4),
        cut in proptest::option::of(any::<usize>()),
    ) {
        let format = [GzipFormat::Zlib, GzipFormat::Gzip, GzipFormat::Deflate][fmt];
        let mut packed = compress(&data, None, format);
        for (at, x) in flips {
            let len = packed.len();
            packed[at % len] ^= x;
        }
        if let Some(c) = cut {
            packed.truncate(c % (packed.len() + 1));
        }
        let _ = read_all(format, &packed);
        if let Ok(mut s) = GzipDecompressorInputStream::auto_detect(MemoryInputStream::new(&packed)) {
            let _ = s.set_position(100);
            let _ = s.set_position(0);
        }
    }
}
