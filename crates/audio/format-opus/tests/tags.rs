// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3: `OpusTags` fields become metadata.

mod common;

use common::*;
use syrp_format_api::{MetadataItem, Tag};

/// An `OpusTags` packet.
fn tags_packet(vendor: &str, fields: &[&str]) -> Vec<u8> {
    let mut t = b"OpusTags".to_vec();
    t.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    t.extend_from_slice(vendor.as_bytes());
    t.extend_from_slice(&(fields.len() as u32).to_le_bytes());
    for f in fields {
        t.extend_from_slice(&(f.len() as u32).to_le_bytes());
        t.extend_from_slice(f.as_bytes());
    }
    t
}

fn with_tags(tags: Vec<u8>) -> Vec<u8> {
    build(
        &[sine(440.0, 0.4, 4800)],
        &Build {
            tags: Some(tags),
            ..Build::new(1)
        },
    )
    .bytes
}

#[test]
fn b3_fields_map_to_tags_whatever_their_case() {
    let t = tags_packet(
        "libopus 1.5",
        &[
            "title=A",
            "ARTIST=B",
            "Album=C",
            "genre=D",
            "DATE=2026",
            "DESCRIPTION=E",
            "tracknumber=3",
            "COPYRIGHT=F",
            "encoder=G",
            "Mood=calm",
            "no equals sign",
        ],
    );
    let r = reader(with_tags(t));
    let items = r.metadata().items();
    assert_eq!(
        items[0],
        MetadataItem::Other("vendor".into(), b"libopus 1.5".to_vec())
    );
    let expect = [
        (Tag::Title, "A"),
        (Tag::Artist, "B"),
        (Tag::Album, "C"),
        (Tag::Genre, "D"),
        (Tag::Date, "2026"),
        (Tag::Comment, "E"),
        (Tag::TrackNumber, "3"),
        (Tag::Copyright, "F"),
        (Tag::Encoder, "G"),
        (Tag::Custom("Mood".into()), "calm"),
    ];
    assert_eq!(items.len(), 1 + expect.len());
    for (item, (tag, value)) in items[1..].iter().zip(expect) {
        assert_eq!(*item, MetadataItem::Tag(tag, value.into()));
    }
}

#[test]
fn b3_comment_and_description_are_both_the_comment_tag() {
    let r = reader(with_tags(tags_packet(
        "v",
        &["COMMENT=one", "DESCRIPTION=two"],
    )));
    let all: Vec<_> = r.metadata().items()[1..].to_vec();
    assert_eq!(all[0], MetadataItem::Tag(Tag::Comment, "one".into()));
    assert_eq!(all[1], MetadataItem::Tag(Tag::Comment, "two".into()));
}

#[test]
fn b3_r128_gain_tags_are_kept_but_not_applied_syrp_choice() {
    let tagged = with_tags(tags_packet(
        "v",
        &["R128_TRACK_GAIN=2560", "R128_ALBUM_GAIN=-512"],
    ));
    let mut tagged_r = reader(tagged);
    assert_eq!(
        tagged_r.metadata().items()[1],
        MetadataItem::Tag(Tag::Custom("R128_TRACK_GAIN".into()), "2560".into())
    );
    assert_eq!(
        tagged_r.metadata().items()[2],
        MetadataItem::Tag(Tag::Custom("R128_ALBUM_GAIN".into()), "-512".into())
    );
    let plain_stream = build(&[sine(440.0, 0.4, 4800)], &Build::new(1)).bytes;
    let mut a = reader(plain_stream);
    assert_eq!(read(&mut *a, 0, 4800), read(&mut *tagged_r, 0, 4800));
}

#[test]
fn b3_pictures_become_other_items_with_the_decoded_block() {
    let r = reader(with_tags(tags_packet(
        "v",
        &[
            "METADATA_BLOCK_PICTURE=TWFuTQ==",
            "metadata_block_picture=not base64!",
        ],
    )));
    let items = r.metadata().items();
    assert_eq!(
        items[1],
        MetadataItem::Other("METADATA_BLOCK_PICTURE".into(), b"ManM".to_vec())
    );
    // A value that is not base64 is kept as the text it is.
    assert_eq!(
        items[2],
        MetadataItem::Other("METADATA_BLOCK_PICTURE".into(), b"not base64!".to_vec())
    );
}

#[test]
fn b3_malformed_tags_give_a_coded_error() {
    let bad = |t: Vec<u8>| open_code(with_tags(t));
    let mut long_vendor = tags_packet("v", &[]);
    long_vendor[8] = 0xFF;
    assert_eq!(bad(long_vendor), "SYRP-FORMAT-0306");
    let mut many = tags_packet("v", &["A=b"]);
    many[13] = 0xFF;
    assert_eq!(bad(many), "SYRP-FORMAT-0306");
    let mut field = tags_packet("v", &["A=b"]);
    field[17] = 0xFF;
    assert_eq!(bad(field), "SYRP-FORMAT-0306");
    assert_eq!(bad(b"OpusTags".to_vec()), "SYRP-FORMAT-0306");
    assert_eq!(bad(tags_packet("v", &["A=b"])), "ok");
}
