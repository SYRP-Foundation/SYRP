// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Vorbis comment fields to and from [`Tag`]s (Vorbis comment convention: names compare ASCII
//! case-insensitively, printable ASCII without `=`).

use syrp_format_api::Tag;

const KNOWN: [(&str, Tag); 10] = [
    ("TITLE", Tag::Title),
    ("ARTIST", Tag::Artist),
    ("ALBUM", Tag::Album),
    ("GENRE", Tag::Genre),
    ("DATE", Tag::Date),
    ("COMMENT", Tag::Comment),
    ("DESCRIPTION", Tag::Comment),
    ("TRACKNUMBER", Tag::TrackNumber),
    ("COPYRIGHT", Tag::Copyright),
    ("ENCODER", Tag::Encoder),
];

/// The tag a comment field name stands for; other names are kept as written.
pub(crate) fn tag_for(name: &str) -> Tag {
    KNOWN
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map_or_else(|| Tag::Custom(name.to_owned()), |(_, t)| t.clone())
}

/// The field name written for `tag`, or `None` when Vorbis comments cannot hold the name
/// (empty, `=`, or anything outside printable ASCII).
pub(crate) fn name_for(tag: &Tag) -> Option<&str> {
    match tag {
        Tag::Custom(name) => (!name.is_empty()
            && name
                .bytes()
                .all(|c| (0x20..=0x7D).contains(&c) && c != b'='))
        .then_some(name.as_str()),
        // COMMENT, not DESCRIPTION, so a tag read as `Comment` is written back unchanged.
        known => KNOWN.iter().find(|(_, t)| t == known).map(|(k, _)| *k),
    }
}
