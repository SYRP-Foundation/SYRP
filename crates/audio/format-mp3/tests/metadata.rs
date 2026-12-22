// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3: ID3v2.2/2.3/2.4, ID3v1 and APEv2 tags built from the id3.org layouts.

mod common;

use common::*;
use syrp_format_api::{MetadataItem, Tag};

fn syncsafe(n: usize) -> [u8; 4] {
    [
        (n >> 21) as u8 & 0x7F,
        (n >> 14) as u8 & 0x7F,
        (n >> 7) as u8 & 0x7F,
        n as u8 & 0x7F,
    ]
}

/// One frame of `version` (2, 3 or 4) with the second flag byte `flag`.
fn frame(version: u8, id: &str, flag: u8, data: &[u8]) -> Vec<u8> {
    let mut f = id.as_bytes().to_vec();
    match version {
        2 => f.extend(&(data.len() as u32).to_be_bytes()[1..]),
        3 => f.extend((data.len() as u32).to_be_bytes()),
        _ => f.extend(syncsafe(data.len())),
    }
    if version > 2 {
        f.extend([0, flag]);
    }
    f.extend(data);
    f
}

fn tag(version: u8, flags: u8, body: &[u8]) -> Vec<u8> {
    let mut t = vec![b'I', b'D', b'3', version, 0, flags];
    t.extend(syncsafe(body.len()));
    t.extend(body);
    t
}

fn audio() -> Vec<u8> {
    silent_frames(V1_STEREO, 3)
}

fn items(tag_bytes: Vec<u8>) -> Vec<MetadataItem> {
    let r = open([tag_bytes, audio()].concat()).unwrap();
    r.metadata().items().to_vec()
}

fn t(tag: Tag, v: &str) -> MetadataItem {
    MetadataItem::Tag(tag, v.to_owned())
}

fn utf16(s: &str, bom: bool) -> Vec<u8> {
    let mut v = if bom { vec![0xFF, 0xFE] } else { vec![] };
    for u in s.encode_utf16() {
        v.extend(if bom {
            u.to_le_bytes()
        } else {
            u.to_be_bytes()
        });
    }
    v
}

fn text(enc: u8, body: &[u8]) -> Vec<u8> {
    [&[enc][..], body].concat()
}

#[test]
fn b3_text_frames_map_to_tags_in_every_version() {
    let ids: [[&str; 3]; 3] = [
        ["TT2", "TP1", "TAL"],
        ["TIT2", "TPE1", "TALB"],
        ["TIT2", "TPE1", "TALB"],
    ];
    for (v, ids) in [(2u8, ids[0]), (3, ids[1]), (4, ids[2])] {
        let mut body = frame(v, ids[0], 0, &text(0, b"Caf\xE9"));
        body.extend(frame(
            v,
            ids[1],
            0,
            &text(1, &utf16("Zo\u{eb} \u{1F3B5}", true)),
        ));
        let (enc, bytes) = if v == 4 {
            (3, "\u{e5}lbum".as_bytes().to_vec())
        } else {
            (1, utf16("\u{e5}lbum", true))
        };
        body.extend(frame(v, ids[2], 0, &text(enc, &bytes)));
        let got = items(tag(v, 0, &body));
        assert_eq!(
            got,
            [
                t(Tag::Title, "Caf\u{e9}"),
                t(Tag::Artist, "Zo\u{eb} \u{1F3B5}"),
                t(Tag::Album, "\u{e5}lbum")
            ],
            "v2.{v}"
        );
    }
    let be = frame(4, "TPE1", 0, &text(2, &utf16("BE", false)));
    assert_eq!(items(tag(4, 0, &be)), [t(Tag::Artist, "BE")]);
}

#[test]
fn b3_every_mapped_frame_id() {
    let cases = [
        (4, "TCON", Tag::Genre),
        (4, "TDRC", Tag::Date),
        (3, "TYER", Tag::Date),
        (4, "TRCK", Tag::TrackNumber),
        (4, "TCOP", Tag::Copyright),
        (4, "TSSE", Tag::Encoder),
        (3, "TENC", Tag::Encoder),
        (2, "TYE", Tag::Date),
        (2, "TRK", Tag::TrackNumber),
        (2, "TCR", Tag::Copyright),
        (2, "TCO", Tag::Genre),
        (2, "TEN", Tag::Encoder),
    ];
    for (v, id, tag_) in cases {
        let got = items(tag(v, 0, &frame(v, id, 0, &text(0, b"x"))));
        assert_eq!(got, [t(tag_, "x")], "{id}");
    }
}

#[test]
fn b3_comment_custom_text_and_multiple_values() {
    let mut comm = text(0, b"eng");
    comm.extend(b"desc\0hello");
    let mut txxx = text(0, b"MOOD");
    txxx.extend(b"\0calm");
    let mut body = frame(3, "COMM", 0, &comm);
    body.extend(frame(3, "TXXX", 0, &txxx));
    body.extend(frame(3, "TBPM", 0, &text(0, b"120\0")));
    body.extend(frame(4, "TPE1", 0, &text(0, b"A\0B\0")));
    assert_eq!(
        items(tag(3, 0, &body)),
        [
            t(Tag::Comment, "hello"),
            t(Tag::Custom("MOOD".into()), "calm"),
            t(Tag::Custom("TBPM".into()), "120"),
            t(Tag::Artist, "A/B")
        ]
    );
}

#[test]
fn b3_other_frames_are_kept_unchanged() {
    let apic = vec![0, b'i', 0, 3, 0, 0xFF, 0xD8, 0x00, 0xFF];
    let got = items(tag(3, 0, &frame(3, "APIC", 0, &apic)));
    assert_eq!(got, [MetadataItem::Other("APIC".into(), apic)]);
    let got = items(tag(2, 0, &frame(2, "PIC", 0, &[1, 2, 3])));
    assert_eq!(got, [MetadataItem::Other("PIC".into(), vec![1, 2, 3])]);
}

#[test]
fn b3_unsynchronisation_is_undone() {
    // v2.3: the whole tag is unsynchronised; the stored size counts the inserted zeros.
    let f = frame(3, "APIC", 0, &[0xFF, 0xFB, 0x01]);
    let stored: Vec<u8> = f
        .iter()
        .flat_map(|&b| if b == 0xFF { vec![0xFF, 0] } else { vec![b] })
        .collect();
    assert_eq!(
        items(tag(3, 0x80, &stored)),
        [MetadataItem::Other("APIC".into(), vec![0xFF, 0xFB, 0x01])]
    );
    // v2.4: the frame flag marks one frame; its size counts the stored bytes.
    let got = items(tag(4, 0, &frame(4, "APIC", 0x02, &[0xFF, 0, 0xFB])));
    assert_eq!(got, [MetadataItem::Other("APIC".into(), vec![0xFF, 0xFB])]);
}

#[test]
fn b3_extended_header_footer_and_padding() {
    let mut body = vec![0, 0, 0, 6, 0, 0, 0, 0, 0, 0]; // v2.3: size 6 after the size field
    body.extend(frame(3, "TIT2", 0, &text(0, b"T")));
    body.extend([0; 20]);
    assert_eq!(items(tag(3, 0x40, &body)), [t(Tag::Title, "T")]);
    let mut body = [&syncsafe(6)[..], &[1, 0]].concat(); // v2.4: size counts itself
    body.extend(frame(4, "TIT2", 0, &text(0, b"U")));
    let mut with_footer = tag(4, 0x50, &body);
    with_footer.extend(b"3DI\x04\x00\x10\0\0\0\0");
    assert_eq!(items(with_footer), [t(Tag::Title, "U")]);
}

#[test]
fn b3_id3v1_is_read_only_without_id3v2_syrp_choice() {
    let mut v1 = [0u8; 128];
    v1[..3].copy_from_slice(b"TAG");
    for (at, s) in [
        (3, &b"Old title"[..]),
        (33, b"Old artist"),
        (63, b"Old album"),
        (93, b"1999"),
        (97, b"note"),
    ] {
        v1[at..at + s.len()].copy_from_slice(s);
    }
    v1[126] = 7;
    v1[127] = 17;
    let only_v1 = open([audio(), v1.to_vec()].concat()).unwrap();
    assert_eq!(only_v1.length(), 3 * 1152);
    assert_eq!(
        only_v1.metadata().items(),
        [
            t(Tag::Title, "Old title"),
            t(Tag::Artist, "Old artist"),
            t(Tag::Album, "Old album"),
            t(Tag::Date, "1999"),
            t(Tag::Comment, "note"),
            t(Tag::TrackNumber, "7"),
            t(Tag::Genre, "17")
        ]
    );
    let both = open(
        [
            tag(3, 0, &frame(3, "TIT2", 0, &text(0, b"New"))),
            audio(),
            v1.to_vec(),
        ]
        .concat(),
    )
    .unwrap();
    assert_eq!(both.metadata().items(), [t(Tag::Title, "New")]);
}

#[test]
fn b3_apev2_is_skipped_for_audio_and_kept_syrp_choice() {
    let mut ape = Vec::new();
    ape.extend(b"APETAGEX");
    ape.extend(2000u32.to_le_bytes());
    ape.extend(32u32.to_le_bytes());
    ape.extend(0u32.to_le_bytes());
    ape.extend(0x8000_0000u32.to_le_bytes());
    ape.extend([0u8; 8]);
    let mut full = ape.clone();
    full.extend(&ape); // header + footer, no items
    let r = open([audio(), full.clone()].concat()).unwrap();
    assert_eq!(r.length(), 3 * 1152);
    assert_eq!(
        r.metadata().items(),
        [MetadataItem::Other("APE".into(), full)]
    );
}

#[test]
fn b3_malformed_tags_have_coded_errors() {
    let bad = |bytes: Vec<u8>| {
        open([bytes, audio()].concat())
            .err()
            .expect("error")
            .to_string()
    };
    // A frame that claims more bytes than the tag holds.
    let mut f = frame(3, "TIT2", 0, b"\0abc");
    f[7] = 50;
    assert!(bad(tag(3, 0, &f)).contains("SYRP-FORMAT-0207"));
    assert!(bad(tag(3, 0, &frame(3, "TIT2", 0, &text(9, b"x")))).contains("0207"));
    assert!(bad(tag(3, 0, &frame(3, "TIT2", 0, &text(1, b"xy")))).contains("0207"));
    assert!(bad(tag(3, 0, &frame(3, "tit2", 0, b"\0x"))).contains("0207"));
    assert!(bad(tag(2, 0x40, &[])).contains("SYRP-FORMAT-0208"));
}

#[test]
fn b3_v24_group_and_length_bytes_are_stripped() {
    // Grouping flag (0x40) puts one byte first, the data length indicator (0x01) four after it.
    let mut data = vec![7, 0, 0, 0, 2];
    data.extend(text(0, b"G"));
    assert_eq!(
        items(tag(4, 0, &frame(4, "TIT2", 0x41, &data))),
        [t(Tag::Title, "G")]
    );
    assert_eq!(
        items(tag(
            4,
            0,
            &frame(
                4,
                "TIT2",
                0x40,
                &[[9u8].as_slice(), &text(0, b"H")].concat()
            )
        )),
        [t(Tag::Title, "H")]
    );
}
