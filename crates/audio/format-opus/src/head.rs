// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The `OpusHead` identification packet and channel layouts (RFC 7845 section 5.1).

use syrp_audio_api::ChannelSet;

use crate::error::OpusError;

/// The leading bytes of the identification packet.
pub(crate) const MAGIC: &[u8; 8] = b"OpusHead";

/// A parsed `OpusHead` packet, with the channel mapping filled in for family 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Head {
    pub(crate) channels: u8,
    /// Samples at 48 kHz to discard from the start of the decoded output.
    pub(crate) pre_skip: u16,
    /// Output gain in Q7.8 dB.
    pub(crate) gain_q8: i16,
    pub(crate) family: u8,
    pub(crate) streams: u8,
    pub(crate) coupled: u8,
    pub(crate) mapping: Vec<u8>,
}

/// (streams, coupled streams) RFC 7845 section 5.1.1.2 fixes for family 1 with 1 to 8 channels.
pub(crate) const FAMILY1: [(u8, u8); 8] = [
    (1, 0),
    (1, 1),
    (2, 1),
    (2, 2),
    (3, 2),
    (4, 2),
    (5, 2),
    (5, 3),
];

/// For family 1 with `n` channels, where each channel of Vorbis order lands in a
/// [`ChannelSet`] of the same size (Syrp's canonical speaker order).
pub(crate) const VORBIS_TO_SYRP: [&[usize]; 8] = [
    &[0],
    &[0, 1],
    &[0, 2, 1],
    &[0, 1, 2, 3],
    &[0, 2, 1, 3, 4],
    &[0, 2, 1, 4, 5, 3],
    &[0, 2, 1, 4, 5, 6, 3],
    &[0, 2, 1, 4, 5, 6, 7, 3],
];

/// The layout Opus family 0 and 1 give `n` channels (1 to 8).
pub(crate) fn canonical(n: u8) -> ChannelSet {
    match n {
        1 => ChannelSet::mono(),
        2 => ChannelSet::stereo(),
        3 => ChannelSet::lcr(),
        4 => ChannelSet::quadraphonic(),
        5 => ChannelSet::surround_5_0(),
        6 => ChannelSet::surround_5_1(),
        7 => ChannelSet::surround_6_1(),
        _ => ChannelSet::surround_7_1(),
    }
}

impl Head {
    /// Parses and checks an `OpusHead` packet.
    pub(crate) fn parse(p: &[u8]) -> Result<Self, OpusError> {
        let bad = |reason| OpusError::BadHead { reason };
        if p.len() < 19 || &p[..8] != MAGIC {
            return Err(bad("shorter than the 19-byte fixed part"));
        }
        if p[8] >> 4 != 0 {
            return Err(OpusError::Unsupported {
                reason: "OpusHead version is not 0",
            });
        }
        let channels = p[9];
        if channels == 0 {
            return Err(bad("zero channels"));
        }
        let pre_skip = u16::from_le_bytes([p[10], p[11]]);
        let gain_q8 = i16::from_le_bytes([p[16], p[17]]);
        let family = p[18];
        let n = usize::from(channels);
        let (streams, coupled, mapping) = match family {
            0 => {
                if channels > 2 {
                    return Err(bad("mapping family 0 has at most 2 channels"));
                }
                (1, channels - 1, (0..channels).collect())
            }
            1 | 255 => {
                if family == 1 && channels > 8 {
                    return Err(bad("mapping family 1 has at most 8 channels"));
                }
                let table = p
                    .get(19..21 + n)
                    .ok_or_else(|| bad("channel mapping table is cut short"))?;
                let (streams, coupled, mapping) = (table[0], table[1], &table[2..]);
                if streams == 0
                    || coupled > streams
                    || usize::from(streams) + usize::from(coupled) > 255
                {
                    return Err(bad("stream counts are impossible"));
                }
                if family == 1 && (streams, coupled) != FAMILY1[n - 1] {
                    return Err(bad("stream counts do not match the family 1 layout"));
                }
                let used = u16::from(streams) + u16::from(coupled);
                if mapping.iter().any(|&m| m != 255 && u16::from(m) >= used) {
                    return Err(bad("a channel maps to a stream that does not exist"));
                }
                (streams, coupled, mapping.to_vec())
            }
            _ => {
                return Err(OpusError::Unsupported {
                    reason: "channel mapping family is not 0, 1 or 255",
                });
            }
        };
        Ok(Self {
            channels,
            pre_skip,
            gain_q8,
            family,
            streams,
            coupled,
            mapping,
        })
    }

    /// The channel layout the decoded audio has.
    pub(crate) fn channel_set(&self) -> ChannelSet {
        if self.family == 255 {
            ChannelSet::discrete(u32::from(self.channels))
        } else {
            canonical(self.channels)
        }
    }

    /// For each channel of the decoded output, its index in [`channel_set`](Self::channel_set).
    pub(crate) fn syrp_index(&self) -> Vec<usize> {
        if self.family == 1 {
            VORBIS_TO_SYRP[usize::from(self.channels) - 1].to_vec()
        } else {
            (0..usize::from(self.channels)).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn head_bytes(channels: u8, family: u8, table: &[u8]) -> Vec<u8> {
        let mut p = b"OpusHead\x01".to_vec();
        p.push(channels);
        p.extend_from_slice(&312u16.to_le_bytes());
        p.extend_from_slice(&44_100u32.to_le_bytes());
        p.extend_from_slice(&0i16.to_le_bytes());
        p.push(family);
        p.extend_from_slice(table);
        p
    }

    #[test]
    fn b2_head_family_0_and_1_parse_with_their_layouts() {
        let h = Head::parse(&head_bytes(2, 0, &[])).unwrap();
        assert_eq!((h.pre_skip, h.streams, h.coupled), (312, 1, 1));
        assert_eq!(h.channel_set(), ChannelSet::stereo());
        let t = [4, 2, 0, 4, 1, 2, 3, 5];
        let h = Head::parse(&head_bytes(6, 1, &t)).unwrap();
        assert_eq!(h.channel_set(), ChannelSet::surround_5_1());
        assert_eq!(h.syrp_index(), [0, 2, 1, 4, 5, 3]);
        let h = Head::parse(&head_bytes(3, 255, &[3, 0, 0, 1, 2])).unwrap();
        assert_eq!(h.channel_set(), ChannelSet::discrete(3));
    }

    #[test]
    fn b2_head_rejects_what_an_encoder_cannot_produce() {
        let code = |e: OpusError| syrp_error::Diagnostic::code(&e).as_str().to_owned();
        let err = |b: Vec<u8>| code(Head::parse(&b).unwrap_err());
        assert_eq!(err(head_bytes(0, 0, &[])), "SYRP-FORMAT-0301");
        assert_eq!(err(head_bytes(3, 0, &[])), "SYRP-FORMAT-0301");
        assert_eq!(err(head_bytes(6, 1, &[4, 2, 0, 4])), "SYRP-FORMAT-0301");
        assert_eq!(err(head_bytes(2, 1, &[2, 1, 0, 1])), "SYRP-FORMAT-0301");
        assert_eq!(err(head_bytes(2, 255, &[1, 1, 0, 9])), "SYRP-FORMAT-0301");
        assert_eq!(err(head_bytes(2, 2, &[])), "SYRP-FORMAT-0302");
        let mut v2 = head_bytes(1, 0, &[]);
        v2[8] = 0x10;
        assert_eq!(err(v2), "SYRP-FORMAT-0302");
        assert_eq!(err(b"OpusHead".to_vec()), "SYRP-FORMAT-0301");
    }
}
