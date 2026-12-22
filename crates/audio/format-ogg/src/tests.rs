// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1 tests, and tests of the page layer. Pages are built from RFC 3533's layout.

use std::io::Cursor;

use syrp_error::Diagnostic;
use syrp_format_api::{AudioFormat, ReadSeek};

use crate::OggError;
use crate::OggVorbisAudioFormat;
use crate::page::{Assembler, FLAG_BOS, FLAG_CONTINUED, FLAG_EOS, find_page, head_at, read_page};

/// An Ogg page holding `packets` (each under 255 bytes), checksummed.
fn page(flags: u8, granule: i64, seq: u32, packets: &[&[u8]]) -> Vec<u8> {
    let mut p = b"OggS\0".to_vec();
    p.push(flags);
    p.extend(granule.to_le_bytes());
    p.extend(7u32.to_le_bytes());
    p.extend(seq.to_le_bytes());
    p.extend([0; 4]);
    p.push(packets.len() as u8);
    p.extend(packets.iter().map(|k| k.len() as u8));
    p.extend(packets.iter().flat_map(|k| k.iter().copied()));
    let crc = p.iter().fold(0u32, |mut c, &b| {
        c ^= u32::from(b) << 24;
        for _ in 0..8 {
            c = if c >> 31 == 1 {
                (c << 1) ^ 0x04C1_1DB7
            } else {
                c << 1
            };
        }
        c
    });
    p[22..26].copy_from_slice(&crc.to_le_bytes());
    p
}

fn source(bytes: Vec<u8>) -> Box<dyn ReadSeek> {
    Box::new(Cursor::new(bytes))
}

#[test]
fn b1_name_extensions_and_writer_lists() {
    let f = OggVorbisAudioFormat::new();
    assert_eq!(
        (f.name(), f.file_extensions()),
        ("Ogg-Vorbis file", &["ogg", "oga"][..])
    );
    assert!(f.matches_extension("a.OGA") && !f.matches_extension("a.opus"));
    assert!(f.sample_rates().windows(2).all(|w| w[0] < w[1]) && f.bit_depths().contains(&32));
}

#[test]
fn b1_can_read_accepts_only_vorbis_streams() {
    let f = OggVorbisAudioFormat::new();
    let vorbis = page(FLAG_BOS, 0, 0, &[b"\x01vorbis\0\0\0\0"]);
    assert!(f.can_read(&vorbis) && f.can_read(&[&vorbis[..], &[0; 100]].concat()));
    // Streams that start with an Opus or FLAC identification packet, or without the
    // beginning-of-stream flag, and short or foreign input.
    let opus = page(FLAG_BOS, 0, 0, &[b"OpusHead\x01\x02"]);
    let flac = page(FLAG_BOS, 0, 0, &[b"\x7fFLAC\x01\0\0\0"]);
    let middle = page(0, 0, 0, &[b"\x01vorbis\0\0\0\0"]);
    for bad in [
        &opus[..],
        &flac,
        &middle,
        &vorbis[..30],
        b"",
        b"OggS",
        b"RIFF....WAVE",
    ] {
        assert!(!f.can_read(bad), "{bad:?}");
    }
}

#[test]
fn b1_reading_is_not_available_yet() {
    let err = OggVorbisAudioFormat::new()
        .create_reader(source(Vec::new()))
        .err()
        .unwrap();
    assert!(err.to_string().contains("next increment"), "{err}");
}

#[test]
fn b2_pages_parse_and_resynchronise() {
    let (a, b) = (
        page(FLAG_BOS, 0, 0, &[b"abc"]),
        page(FLAG_EOS, 1000, 1, &[b"de", b"f"]),
    );
    let bytes = [&b"junk OggS junk"[..], &a, &b].concat();
    let mut src = source(bytes.clone());
    let first = find_page(&mut *src, 0, bytes.len() as u64)
        .unwrap()
        .unwrap();
    assert_eq!((first.offset, first.flags, first.seq), (14, FLAG_BOS, 0));
    let second = head_at(&mut *src, first.end()).unwrap().unwrap();
    assert_eq!(
        (second.granule, second.serial, second.body_len()),
        (1000, 7, 3)
    );
    assert!(
        find_page(&mut *src, 14 + a.len() as u64 + 1, second.end())
            .unwrap()
            .is_none()
    );
    assert!(head_at(&mut *src, 3).unwrap().is_none());
}

#[test]
fn b2_checksum_and_length_are_checked() {
    let mut bytes = page(0, 5, 0, &[b"payload"]);
    let len = bytes.len() as u64;
    let head = head_at(&mut *source(bytes.clone()), 0).unwrap().unwrap();
    assert!(read_page(&mut *source(bytes.clone()), head, len).is_ok());
    assert!(matches!(
        read_page(&mut *source(bytes.clone()), head, len - 1),
        Err(OggError::Truncated)
    ));
    bytes[30] ^= 1;
    let err = read_page(&mut *source(bytes), head, len).err().unwrap();
    assert_eq!(err.code().as_str(), "SYRP-FORMAT-0101");
}

#[test]
fn b2_packets_continue_across_pages() {
    // A 255-byte segment does not end its packet, so the next page's continued flag finishes it.
    let long = [9u8; 255];
    let one = page(0, -1, 0, &[b"first", &long]);
    let two = page(FLAG_CONTINUED, 9, 1, &[b"tail", b"third"]);
    let read = |bytes: &[u8]| {
        let head = head_at(&mut *source(bytes.to_vec()), 0).unwrap().unwrap();
        read_page(&mut *source(bytes.to_vec()), head, bytes.len() as u64).unwrap()
    };
    let mut asm = Assembler::default();
    assert_eq!(asm.push(&read(&one), true).unwrap(), [b"first".to_vec()]);
    assert!(asm.has_partial());
    let done = asm.push(&read(&two), false).unwrap();
    assert_eq!(
        (done[0].len(), &done[0][254..], &done[1][..]),
        (259, &b"\x09tail"[..], &b"third"[..])
    );
    // A page that continues a packet the assembler never saw drops that fragment.
    let mut fresh = Assembler::default();
    assert_eq!(fresh.push(&read(&two), true).unwrap(), [b"third".to_vec()]);
    assert!(!fresh.has_partial());
}
