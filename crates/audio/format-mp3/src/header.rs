// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The four-byte MPEG audio frame header, from the layout ISO/IEC 11172-3 and 13818-3 publish.

/// MPEG version of a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Version {
    V1,
    V2,
    V25,
}

/// A decoded frame header. Only Layer III headers are kept; other layers are `Layer::Other`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Header {
    pub(crate) version: Version,
    pub(crate) layer3: bool,
    /// Bitrate in kbit/s; `None` for the free-format index.
    pub(crate) bitrate_kbps: Option<u32>,
    pub(crate) sample_rate: u32,
    pub(crate) padding: bool,
    pub(crate) crc: bool,
    pub(crate) mono: bool,
}

const BITRATES_V1: [u32; 15] = [
    0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
];
const BITRATES_V2: [u32; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];

impl Header {
    /// Parses four bytes; `None` when they are not a plausible header (bad sync, reserved
    /// version, reserved layer, bad bitrate index or reserved sample-rate index).
    pub(crate) fn parse(b: [u8; 4]) -> Option<Self> {
        if b[0] != 0xFF || b[1] & 0xE0 != 0xE0 {
            return None;
        }
        let version = match (b[1] >> 3) & 3 {
            0 => Version::V25,
            2 => Version::V2,
            3 => Version::V1,
            _ => return None,
        };
        let layer3 = match (b[1] >> 1) & 3 {
            1 => true,
            2 | 3 => false,
            _ => return None,
        };
        let index = usize::from(b[2] >> 4);
        if index == 15 {
            return None;
        }
        let rate_index = usize::from((b[2] >> 2) & 3);
        if rate_index == 3 {
            return None;
        }
        let rates: [u32; 3] = match version {
            Version::V1 => [44_100, 48_000, 32_000],
            Version::V2 => [22_050, 24_000, 16_000],
            Version::V25 => [11_025, 12_000, 8_000],
        };
        let table = if version == Version::V1 {
            &BITRATES_V1
        } else {
            &BITRATES_V2
        };
        Some(Self {
            version,
            layer3,
            bitrate_kbps: (index != 0).then(|| table[index]),
            sample_rate: rates[rate_index],
            padding: b[2] & 2 != 0,
            crc: b[1] & 1 == 0,
            mono: b[3] >> 6 == 3,
        })
    }

    /// Frames of audio per header: 1152 for MPEG-1, 576 for MPEG-2 and 2.5.
    pub(crate) fn samples_per_frame(&self) -> u32 {
        if self.version == Version::V1 {
            1152
        } else {
            576
        }
    }

    /// Frame length in bytes including the header, for a Layer III frame with a fixed bitrate.
    pub(crate) fn frame_len(&self) -> Option<usize> {
        let kbps = self.bitrate_kbps?;
        let body = self.samples_per_frame() / 8 * kbps * 1000 / self.sample_rate;
        Some((body + u32::from(self.padding)) as usize)
    }

    /// Side-information size in bytes.
    pub(crate) fn side_info_len(&self) -> usize {
        match (self.version == Version::V1, self.mono) {
            (true, true) => 17,
            (true, false) => 32,
            (false, true) => 9,
            (false, false) => 17,
        }
    }

    /// Whether `other` can follow this header in one stream: same version, layer, sample rate and
    /// channel count. Bitrate and padding may differ (variable bitrate).
    pub(crate) fn consistent_with(&self, other: &Self) -> bool {
        self.version == other.version
            && self.layer3 == other.layer3
            && self.sample_rate == other.sample_rate
            && self.mono == other.mono
    }
}

/// The header at `at`, if four bytes are there and they parse.
pub(crate) fn header_at(data: &[u8], at: usize) -> Option<Header> {
    let b = data.get(at..at.checked_add(4)?)?;
    Header::parse([b[0], b[1], b[2], b[3]])
}

/// Length in bytes of the ID3v2 tag (header, body and footer) that starts `data`, if one does.
pub(crate) fn id3v2_len(data: &[u8]) -> Option<u64> {
    if data.len() < 10 || &data[..3] != b"ID3" || !(2..=4).contains(&data[3]) || data[4] == 0xFF {
        return None;
    }
    if data[6..10].iter().any(|b| b & 0x80 != 0) {
        return None;
    }
    let size = data[6..10]
        .iter()
        .fold(0u64, |acc, &b| (acc << 7) | u64::from(b));
    let footer = if data[3] == 4 && data[5] & 0x10 != 0 {
        10
    } else {
        0
    };
    Some(10 + size + footer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b1_known_header_lengths() {
        let h = Header::parse([0xFF, 0xFB, 0x90, 0x00]).unwrap();
        assert_eq!((h.frame_len(), h.samples_per_frame()), (Some(417), 1152));
        let h = Header::parse([0xFF, 0xFB, 0x92, 0x00]).unwrap();
        assert_eq!(h.frame_len(), Some(418));
        let h = Header::parse([0xFF, 0xF3, 0x80, 0xC0]).unwrap();
        assert_eq!(
            (h.frame_len(), h.samples_per_frame(), h.mono),
            (Some(208), 576, true)
        );
    }

    #[test]
    fn b1_rejects_reserved_fields() {
        assert!(Header::parse([0xFF, 0xEB, 0x90, 0]).is_none()); // reserved version
        assert!(Header::parse([0xFF, 0xF9, 0x90, 0]).is_none()); // reserved layer
        assert!(Header::parse([0xFF, 0xFB, 0xF0, 0]).is_none()); // bad bitrate
        assert!(Header::parse([0xFF, 0xFB, 0x9C, 0]).is_none()); // bad rate
        assert!(Header::parse([0xFE, 0xFB, 0x90, 0]).is_none()); // no sync
    }

    #[test]
    fn b3_id3v2_length_counts_footer() {
        let mut t = *b"ID3\x04\x00\x10\x00\x00\x00\x05";
        assert_eq!(id3v2_len(&t), Some(25));
        t[5] = 0;
        assert_eq!(id3v2_len(&t), Some(15));
        t[6] = 0x80;
        assert_eq!(id3v2_len(&t), None);
    }
}
