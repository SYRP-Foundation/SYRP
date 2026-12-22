// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1: the format's description and `can_read`.

use syrp_format_api::AudioFormat;
use syrp_format_opus::OpusAudioFormat;

#[test]
fn b1_name_extensions_and_writer_lists() {
    let f = OpusAudioFormat::new();
    assert_eq!(f.name(), "Opus");
    assert_eq!(f.file_extensions(), &["opus"]);
    assert!(f.matches_extension("Take 1.OPUS"));
    assert!(!f.matches_extension("take.ogg"));
    assert_eq!(f.sample_rates(), &[8_000, 12_000, 16_000, 24_000, 48_000]);
    assert_eq!(f.bit_depths(), &[32]);
}

#[test]
fn b1_quality_options_are_bitrates_lowest_first() {
    let q = OpusAudioFormat::quality_options();
    let rates: Vec<u32> = q
        .iter()
        .map(|s| s.split(' ').next().unwrap().parse().unwrap())
        .collect();
    assert!(rates.windows(2).all(|w| w[0] < w[1]), "{q:?}");
}

/// The first bytes of an Ogg page (no checksum needed: `can_read` looks at the header only)
/// whose single packet starts with `packet`.
fn page_start(packet: &[u8]) -> Vec<u8> {
    let mut b = b"OggS\0\x02".to_vec();
    b.extend_from_slice(&[0; 20]);
    b.extend_from_slice(&[1, packet.len() as u8]);
    b.extend_from_slice(packet);
    b
}

#[test]
fn b1_can_read_needs_an_ogg_page_whose_first_packet_is_opus_head() {
    let f = OpusAudioFormat::new();
    let opus = page_start(b"OpusHead\x01\x02");
    assert!(f.can_read(&opus));
    assert!(!f.can_read(&page_start(b"\x01vorbis")));
    assert!(!f.can_read(&opus[..30]));
    assert!(!f.can_read(&opus[..28 + 7]));
    assert!(!f.can_read(b"OggS"));
    assert!(!f.can_read(b"RIFF\0\0\0\0WAVEfmt "));
    assert!(!f.can_read(&[]));
}
