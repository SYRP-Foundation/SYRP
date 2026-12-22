// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The sample formats a WASAPI stream can carry, and frame and time arithmetic.

/// How one sample is stored. All are little-endian and interleaved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Encoding {
    F32,
    I32,
    /// 24 significant bits in the top of a 32-bit container.
    I24In32,
    /// Three bytes per sample.
    I24,
    I16,
}

impl Encoding {
    /// The order exclusive mode tries them in (spec B3).
    pub(crate) const PREFERENCE: [Encoding; 5] = [
        Encoding::F32,
        Encoding::I32,
        Encoding::I24In32,
        Encoding::I24,
        Encoding::I16,
    ];

    /// Bytes one sample occupies.
    pub(crate) const fn bytes(self) -> u16 {
        match self {
            Encoding::F32 | Encoding::I32 | Encoding::I24In32 => 4,
            Encoding::I24 => 3,
            Encoding::I16 => 2,
        }
    }

    /// Bits that carry signal.
    pub(crate) const fn valid_bits(self) -> u16 {
        match self {
            Encoding::F32 | Encoding::I32 => 32,
            Encoding::I24In32 | Encoding::I24 => 24,
            Encoding::I16 => 16,
        }
    }

    /// The encoding with this container and valid size, if this crate converts it.
    pub(crate) const fn from_bits(float: bool, container: u16, valid: u16) -> Option<Self> {
        match (float, container, valid) {
            (true, 32, 32) => Some(Encoding::F32),
            (false, 32, 32) => Some(Encoding::I32),
            (false, 32, 24) => Some(Encoding::I24In32),
            (false, 24, 24) => Some(Encoding::I24),
            (false, 16, 16) => Some(Encoding::I16),
            _ => None,
        }
    }
}

/// A stream format: what a `WAVEFORMATEXTENSIBLE` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct WireFormat {
    pub(crate) encoding: Encoding,
    pub(crate) channels: u16,
    pub(crate) rate: u32,
    /// The Windows speaker-position bits, 0 for "unspecified".
    pub(crate) speakers: u32,
}

impl WireFormat {
    /// The same channels at another rate and encoding.
    pub(crate) const fn with(self, encoding: Encoding, rate: u32) -> Self {
        WireFormat {
            encoding,
            rate,
            ..self
        }
    }
}

/// `REFERENCE_TIME` units (100 ns) in a second.
const HNS_PER_SECOND: u64 = 10_000_000;

/// The nearest whole number of frames in `hns` 100 ns units; 0 for a negative time.
pub(crate) fn hns_to_frames(hns: i64, rate: u32) -> u32 {
    let hns = u64::try_from(hns).unwrap_or(0);
    let frames = hns
        .saturating_mul(u64::from(rate))
        .saturating_add(HNS_PER_SECOND / 2);
    u32::try_from(frames / HNS_PER_SECOND).unwrap_or(u32::MAX)
}

/// Like [`hns_to_frames`], but a started frame counts.
pub(crate) fn hns_to_frames_up(hns: i64, rate: u32) -> u32 {
    let hns = u64::try_from(hns).unwrap_or(0);
    let frames = hns.saturating_mul(u64::from(rate)).div_ceil(HNS_PER_SECOND);
    u32::try_from(frames).unwrap_or(u32::MAX)
}

/// The length of `frames` frames in 100 ns units, rounded to the nearest one.
pub(crate) fn frames_to_hns(frames: u32, rate: u32) -> u64 {
    let rate = u64::from(rate.max(1));
    (u64::from(frames) * HNS_PER_SECOND + rate / 2) / rate
}
