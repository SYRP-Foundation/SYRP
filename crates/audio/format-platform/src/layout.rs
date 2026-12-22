// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Core Audio channel labels to a [`ChannelSet`] and the file channel behind each of its
//! channels. Plain data, so it is tested on every OS.

use syrp_audio_api::{ChannelSet, Speaker};

/// How a file's channels map to the contract's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Layout {
    pub(crate) channels: ChannelSet,
    /// For each file channel, the index of the contract channel it feeds.
    pub(crate) dest: Vec<usize>,
}

/// An `AudioChannelLayout`'s fields, copied out of the OS's variable-length structure.
#[cfg(any(target_os = "macos", target_os = "ios", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawLayout {
    pub(crate) tag: u32,
    pub(crate) bitmap: u32,
    pub(crate) labels: Vec<u32>,
}

#[cfg(any(target_os = "macos", target_os = "ios", test))]
impl RawLayout {
    /// Bytes before the descriptions: tag, bitmap and count, 32 bits each.
    const HEADER: usize = 12;
    /// Bytes per description: label, flags and three coordinates, 32 bits each.
    const DESCRIPTION: usize = 20;

    /// Copies the fields out of native-endian `bytes`; `None` if they are too short.
    pub(crate) fn parse(bytes: &[u8]) -> Option<Self> {
        let word = |at: usize| {
            let b = bytes.get(at..at + 4)?;
            Some(u32::from_ne_bytes(b.try_into().ok()?))
        };
        let (tag, bitmap, count) = (word(0)?, word(4)?, word(8)? as usize);
        let body = bytes.get(Self::HEADER..)?;
        if body.len() / Self::DESCRIPTION < count {
            return None;
        }
        let labels = (0..count)
            .map(|i| word(Self::HEADER + i * Self::DESCRIPTION))
            .collect::<Option<_>>()?;
        Some(Self {
            tag,
            bitmap,
            labels,
        })
    }
}

/// The named sets a file layout can match.
const NAMED: [ChannelSet; 11] = [
    ChannelSet::mono(),
    ChannelSet::stereo(),
    ChannelSet::lcr(),
    ChannelSet::quadraphonic(),
    ChannelSet::surround_5_0(),
    ChannelSet::surround_5_1(),
    ChannelSet::surround_6_0(),
    ChannelSet::surround_6_1(),
    ChannelSet::surround_7_0(),
    ChannelSet::surround_7_1(),
    ChannelSet::surround_7_1_4(),
];

/// The speaker an `AudioChannelLabel` names (values from Apple's `AudioChannelLabel`
/// documentation), or `None` when the contract has no such speaker.
///
/// Core Audio's "surround" pair (5, 6) is the side pair, except next to a "surround direct"
/// pair (10, 11), which is then the side pair and pushes 5 and 6 to the rear. A rear pair
/// (33, 34) without any side pair is the only surround pair, so it counts as the side one.
fn speaker(label: u32, has_direct: bool, has_side: bool) -> Option<Speaker> {
    Some(match label {
        1 | 301 => Speaker::Left,
        2 | 302 => Speaker::Right,
        3 | 42 => Speaker::Centre,
        4 => Speaker::Lfe,
        5 if has_direct => Speaker::LeftRearSurround,
        6 if has_direct => Speaker::RightRearSurround,
        5 | 10 | 55 => Speaker::LeftSurround,
        6 | 11 | 56 => Speaker::RightSurround,
        9 => Speaker::CentreSurround,
        33 if !has_side => Speaker::LeftSurround,
        34 if !has_side => Speaker::RightSurround,
        33 => Speaker::LeftRearSurround,
        34 => Speaker::RightRearSurround,
        13 => Speaker::TopFrontLeft,
        15 => Speaker::TopFrontRight,
        16 | 52 => Speaker::TopRearLeft,
        18 | 54 => Speaker::TopRearRight,
        _ => return None,
    })
}

/// The labels a `WAVEFORMATEXTENSIBLE` channel mask or a Core Audio channel bitmap stands for,
/// in file order. Both use the same 18 bits, and Core Audio numbers its labels in their order,
/// counting from 1. Higher bits give labels no speaker maps to.
#[cfg_attr(
    not(any(windows, test)),
    allow(dead_code, reason = "Media Foundation only")
)]
pub(crate) fn labels_of_mask(mask: u32) -> Vec<u32> {
    (0..32)
        .filter(|bit| mask & (1 << bit) != 0)
        .map(|bit| if bit < 18 { bit + 1 } else { u32::MAX })
        .collect()
}

/// Channels in file order: mono and stereo by count, discrete above that.
pub(crate) fn unlabelled(count: usize) -> Layout {
    let channels = match count {
        1 => ChannelSet::mono(),
        2 => ChannelSet::stereo(),
        n => ChannelSet::discrete(n as u32),
    };
    Layout {
        channels,
        dest: (0..count).collect(),
    }
}

/// The named set whose speakers are exactly `labels`, in any order; otherwise discrete
/// channels in file order.
pub(crate) fn from_labels(labels: &[u32]) -> Layout {
    let has_direct = labels.contains(&10) || labels.contains(&11);
    let has_side = [5, 6, 10, 11, 55, 56].iter().any(|l| labels.contains(l));
    for channels in NAMED {
        if channels.channel_count() != labels.len() {
            continue;
        }
        let dest: Option<Vec<usize>> = labels
            .iter()
            .map(|&l| channels.index_of(speaker(l, has_direct, has_side)?))
            .collect();
        let Some(dest) = dest else { continue };
        // Every channel must be fed: a repeated label would leave another one silent.
        if (0..dest.len()).all(|i| dest.contains(&i)) {
            return Layout { channels, dest };
        }
    }
    Layout {
        channels: ChannelSet::discrete(labels.len() as u32),
        dest: (0..labels.len()).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b2_labels_map_to_named_sets_and_reorder() {
        assert_eq!(from_labels(&[42]).channels, ChannelSet::mono());
        assert_eq!(from_labels(&[2, 1]).dest, [1, 0]);
        // MPEG-4 AAC order: C L R Ls Rs LFE.
        let aac = from_labels(&[3, 1, 2, 5, 6, 4]);
        assert_eq!(aac.channels, ChannelSet::surround_5_1());
        assert_eq!(aac.dest, [2, 0, 1, 4, 5, 3]);
        let rear = from_labels(&[1, 2, 3, 4, 5, 6, 33, 34]);
        assert_eq!(rear, from_labels(&[1, 2, 3, 4, 10, 11, 5, 6]));
        assert_eq!(rear.channels, ChannelSet::surround_7_1());
        assert_eq!(rear.dest, (0..8).collect::<Vec<_>>());
        // A lone rear pair is the surround pair.
        let back = from_labels(&[1, 2, 3, 4, 33, 34]);
        assert_eq!(back.channels, ChannelSet::surround_5_1());
    }

    #[test]
    fn b2_labels_the_contract_cannot_express_are_discrete() {
        for labels in [
            &[1, 1][..],
            &[1, 7],
            &[(1 << 16), (1 << 16) + 1],
            &[1, 2, 9],
        ] {
            let l = from_labels(labels);
            assert_eq!(l.channels, ChannelSet::discrete(labels.len() as u32));
            assert!(l.dest.iter().copied().eq(0..labels.len()));
        }
        assert_eq!(unlabelled(2).channels, ChannelSet::stereo());
        assert_eq!(unlabelled(6).channels, ChannelSet::discrete(6));
    }

    #[test]
    fn b4_channel_masks_map_through_the_same_labels() {
        let set = |mask| from_labels(&labels_of_mask(mask)).channels;
        assert_eq!(set(0x3), ChannelSet::stereo());
        assert_eq!(set(0x4), ChannelSet::mono());
        assert_eq!(set(0x3F), ChannelSet::surround_5_1());
        let side_and_back = from_labels(&labels_of_mask(0x63F));
        assert_eq!(side_and_back.channels, ChannelSet::surround_7_1());
        // The file holds the back pair before the side pair.
        assert_eq!(side_and_back.dest, [0, 1, 2, 3, 6, 7, 4, 5]);
        assert_eq!(set(0x8000_0001), ChannelSet::discrete(2));
    }

    #[test]
    fn b2_raw_layouts_are_bounds_checked() {
        let words = |w: &[u32]| w.iter().flat_map(|v| v.to_ne_bytes()).collect::<Vec<u8>>();
        let two = words(&[0, 0, 2, 1, 0, 0, 0, 0, 2, 0, 0, 0, 0]);
        assert_eq!(RawLayout::parse(&two).unwrap().labels, [1, 2]);
        assert_eq!(RawLayout::parse(&two[..two.len() - 1]), None);
        assert_eq!(RawLayout::parse(&words(&[0, 0, u32::MAX])), None);
        assert_eq!(RawLayout::parse(&two[..11]), None);
        let tagged = RawLayout::parse(&words(&[(101 << 16) | 2, 3, 0])).unwrap();
        assert_eq!(
            (tagged.tag >> 16, tagged.bitmap, tagged.labels.len()),
            (101, 3, 0)
        );
    }
}
