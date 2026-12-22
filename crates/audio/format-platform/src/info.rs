// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Core Audio's info dictionary, markers and regions to contract metadata. Plain data, so it
//! is tested on every OS.

use syrp_format_api::{CuePoint, LoopKind, Metadata, MetadataItem, SampleLoop, Tag};

/// An `AudioFileMarker`'s fields.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Marker {
    pub(crate) id: i32,
    pub(crate) frame: f64,
    pub(crate) name: Option<String>,
}

/// An `AudioFileRegion`'s fields.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Region {
    pub(crate) flags: u32,
    pub(crate) markers: Vec<Marker>,
}

/// Region flags, from Apple's `AudioFileRegionFlags` documentation.
const LOOP_ENABLE: u32 = 1;
const PLAY_FORWARD: u32 = 2;
const PLAY_BACKWARD: u32 = 4;

/// The tag for an info dictionary key (the values of Apple's `kAFInfoDictionary_*` constants);
/// a key without a tag of its own keeps its name.
fn tag_for(key: &str) -> Tag {
    match key {
        "title" => Tag::Title,
        "artist" => Tag::Artist,
        "album" => Tag::Album,
        "genre" => Tag::Genre,
        "year" => Tag::Date,
        "comments" => Tag::Comment,
        "track number" => Tag::TrackNumber,
        "copyright" => Tag::Copyright,
        "encoding application" => Tag::Encoder,
        other => Tag::Custom(other.to_owned()),
    }
}

/// Marker positions are floating point; negative and NaN positions become 0.
fn frame(position: f64) -> u64 {
    position.round() as u64
}

/// The loop a region stands for: `None` without the loop flag, a direction or two positions.
fn sample_loop(region: &Region) -> Option<SampleLoop> {
    let has = |flag| region.flags & flag != 0;
    if !has(LOOP_ENABLE) || region.markers.len() < 2 {
        return None;
    }
    let kind = match (has(PLAY_FORWARD), has(PLAY_BACKWARD)) {
        (true, true) => LoopKind::PingPong,
        (true, false) => LoopKind::Forward,
        (false, true) => LoopKind::Backward,
        (false, false) => return None,
    };
    let frames = || region.markers.iter().map(|m| frame(m.frame));
    SampleLoop::new(kind, frames().min()?, frames().max()?)
}

/// Tags sorted by key (the dictionary has no order), then cue points and loops in file order.
pub(crate) fn metadata(
    mut info: Vec<(String, String)>,
    markers: &[Marker],
    regions: &[Region],
) -> Metadata {
    let mut metadata = Metadata::new();
    info.sort();
    for (key, value) in info {
        metadata.push(MetadataItem::Tag(tag_for(&key), value));
    }
    for m in markers {
        let cue = CuePoint::new(m.id as u32, frame(m.frame));
        metadata.push(MetadataItem::Cue(match &m.name {
            Some(name) if !name.is_empty() => cue.with_label(name.as_str()),
            _ => cue,
        }));
    }
    for l in regions.iter().filter_map(sample_loop) {
        metadata.push(MetadataItem::Loop(l));
    }
    metadata
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker(id: i32, frame: f64, name: &str) -> Marker {
        Marker {
            id,
            frame,
            name: Some(name.to_owned()),
        }
    }

    #[test]
    fn b3_standard_keys_become_tags_and_others_custom() {
        let keys = [
            ("title", Tag::Title),
            ("artist", Tag::Artist),
            ("album", Tag::Album),
            ("genre", Tag::Genre),
            ("year", Tag::Date),
            ("comments", Tag::Comment),
            ("track number", Tag::TrackNumber),
            ("copyright", Tag::Copyright),
            ("encoding application", Tag::Encoder),
            ("tempo", Tag::Custom("tempo".to_owned())),
        ];
        let info = keys
            .iter()
            .map(|(k, _)| ((*k).to_owned(), format!("<{k}>")));
        let m = metadata(info.collect(), &[], &[]);
        assert_eq!(m.len(), keys.len());
        for (k, tag) in &keys {
            assert_eq!(m.tag(tag), Some(format!("<{k}>").as_str()));
        }
    }

    #[test]
    fn b3_markers_become_cue_points() {
        let markers = [marker(1, 10.4, "verse"), marker(-1, -5.0, "")];
        let m = metadata(Vec::new(), &markers, &[]);
        let want = [
            CuePoint::new(1, 10).with_label("verse"),
            CuePoint::new(u32::MAX, 0),
        ];
        assert_eq!(m.items(), want.map(MetadataItem::Cue));
    }

    #[test]
    fn b3_only_looped_regions_become_loops() {
        let region = |flags, frames: &[f64]| Region {
            flags,
            markers: frames.iter().map(|&f| marker(0, f, "")).collect(),
        };
        let regions = [
            region(3, &[100.0, 199.0]),
            region(7, &[50.0, 10.0]),
            region(5, &[0.0, 1.0]),
            region(2, &[0.0, 9.0]),
            region(1, &[0.0, 9.0]),
            region(3, &[4.0]),
        ];
        let m = metadata(Vec::new(), &[], &regions);
        let want = [
            SampleLoop::new(LoopKind::Forward, 100, 199),
            SampleLoop::new(LoopKind::PingPong, 10, 50),
            SampleLoop::new(LoopKind::Backward, 0, 1),
        ];
        assert_eq!(m.items(), want.map(|l| MetadataItem::Loop(l.unwrap())));
    }
}
