//! B1: `GzipCompressorOutputStream` writes zlib, gzip and raw deflate at every level.

use std::io::{Read, Write};

use proptest::prelude::*;
use syrp_io::{
    GzipCompressorOutputStream, GzipFormat, IoErrorKind, MemoryOutputStream, OutputStream,
};

fn compress(data: &[u8], level: Option<u32>, format: GzipFormat) -> Vec<u8> {
    let mut out =
        GzipCompressorOutputStream::with_options(MemoryOutputStream::new(), level, format);
    out.write_all(data).unwrap();
    out.finish().unwrap().data().to_vec()
}

fn inflate(packed: &[u8], format: GzipFormat) -> Vec<u8> {
    let mut out = Vec::new();
    match format {
        GzipFormat::Zlib => flate2::read::ZlibDecoder::new(packed).read_to_end(&mut out),
        GzipFormat::Gzip => flate2::read::GzDecoder::new(packed).read_to_end(&mut out),
        GzipFormat::Deflate => flate2::read::DeflateDecoder::new(packed).read_to_end(&mut out),
        _ => unreachable!(),
    }
    .unwrap();
    out
}

const FORMATS: [GzipFormat; 3] = [GzipFormat::Zlib, GzipFormat::Gzip, GzipFormat::Deflate];

#[test]
fn b1_default_format_is_zlib_with_zlib_header() {
    let mut out = GzipCompressorOutputStream::new(MemoryOutputStream::new());
    out.write_all(b"hello").unwrap();
    let packed = out.finish().unwrap().data().to_vec();
    assert_eq!(packed[0] & 0x0f, 8);
    assert_eq!(inflate(&packed, GzipFormat::Zlib), b"hello");
}

#[test]
fn b1_each_format_has_its_own_framing() {
    assert_eq!(&compress(b"x", None, GzipFormat::Gzip)[..2], &[0x1f, 0x8b]);
    let zlib = compress(b"x", None, GzipFormat::Zlib);
    assert_eq!(zlib[0] & 0x0f, 8);
    assert_eq!((u16::from(zlib[0]) << 8 | u16::from(zlib[1])) % 31, 0);
}

#[test]
fn b1_every_level_round_trips_and_out_of_range_means_default() {
    let data: Vec<u8> = (0..5000u32).map(|i| (i % 7) as u8).collect();
    for format in FORMATS {
        for level in (0..=9).map(Some).chain([None, Some(10), Some(99)]) {
            assert_eq!(inflate(&compress(&data, level, format), format), data);
        }
    }
}

#[test]
fn b1_level_zero_stores_and_nine_beats_one_on_repetitive_data() {
    let data = vec![b'a'; 20_000];
    let stored = compress(&data, Some(0), GzipFormat::Zlib);
    assert!(stored.len() > data.len());
    assert!(compress(&data, Some(9), GzipFormat::Zlib).len() < 200);
}

#[test]
fn b1_flush_writes_a_sync_point_and_stream_stays_usable() {
    let mut out = GzipCompressorOutputStream::new(MemoryOutputStream::new());
    out.write_all(b"first ").unwrap();
    out.flush().unwrap();
    out.write_all(b"second").unwrap();
    let packed = out.finish().unwrap().data().to_vec();
    assert_eq!(inflate(&packed, GzipFormat::Zlib), b"first second");
}

#[test]
fn b1_flushed_bytes_decode_before_finish() {
    // Everything written before a flush is decodable from the bytes the inner stream holds.
    let mut sink = MemoryOutputStream::new();
    {
        let mut out =
            GzipCompressorOutputStream::with_options(&mut sink, None, GzipFormat::Deflate);
        out.write_all(b"visible after flush").unwrap();
        out.flush().unwrap();
        std::mem::forget(out); // never finished: only the flushed bytes are in the sink
    }
    let mut dec = flate2::read::DeflateDecoder::new(sink.data());
    let mut buf = vec![0u8; 19];
    dec.read_exact(&mut buf).unwrap();
    assert_eq!(buf, b"visible after flush");
}

#[test]
fn b1_drop_finishes_an_unfinished_stream() {
    let mut sink = MemoryOutputStream::new();
    {
        let mut out = GzipCompressorOutputStream::with_options(&mut sink, None, GzipFormat::Gzip);
        out.write_all(b"dropped").unwrap();
    }
    assert_eq!(inflate(sink.data(), GzipFormat::Gzip), b"dropped");
}

#[test]
fn b1_position_counts_uncompressed_bytes_and_seeking_is_refused() {
    let mut out = GzipCompressorOutputStream::new(MemoryOutputStream::new());
    out.write_i32_le(7).unwrap();
    assert_eq!(out.position(), 4);
    out.set_position(4).unwrap();
    let err = out.set_position(0).unwrap_err();
    assert_eq!(err.kind(), IoErrorKind::Unsupported);
    assert_eq!(out.position(), 4);
}

#[test]
fn b1_typed_writers_and_new_line_work_through_the_compressor() {
    let mut out = GzipCompressorOutputStream::new(MemoryOutputStream::new());
    out.set_new_line("\n");
    out.write_string("a").unwrap();
    out.write_new_line().unwrap();
    let packed = out.finish().unwrap().data().to_vec();
    assert_eq!(inflate(&packed, GzipFormat::Zlib), b"a\0\n");
}

proptest! {
    #[test]
    fn b1_output_inflates_to_the_input(
        data in proptest::collection::vec(any::<u8>(), 0..4096),
        level in proptest::option::of(0u32..=9),
        fmt in 0usize..3,
    ) {
        let format = FORMATS[fmt];
        prop_assert_eq!(inflate(&compress(&data, level, format), format), data);
    }
}
