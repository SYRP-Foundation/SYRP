// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Conversion between a driver's sample types and `f32`.
//!
//! Integers of `bits` valid bits map to `f32` by a factor of `2^(bits - 1)` both ways, so
//! every integer that `f32` can hold survives a round trip and -1.0 is the lowest integer.
//! Writing rounds to nearest and clamps; NaN becomes 0. Nothing here allocates or blocks.

/// How one sample is stored, apart from its byte order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Encoding {
    /// 16-bit integer.
    I16,
    /// 24-bit integer in three bytes.
    I24,
    /// An integer in the low `bits` bits of a sign-extended 32-bit word: 32, 24, 20, 18 or 16.
    I32 { bits: u32 },
    /// 32-bit float.
    F32,
    /// 64-bit float.
    F64,
}

/// A driver's sample type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SampleType {
    pub(crate) encoding: Encoding,
    pub(crate) big_endian: bool,
}

impl SampleType {
    /// The size of one sample in bytes.
    pub(crate) const fn bytes(self) -> usize {
        match self.encoding {
            Encoding::I16 => 2,
            Encoding::I24 => 3,
            Encoding::I32 { .. } | Encoding::F32 => 4,
            Encoding::F64 => 8,
        }
    }

    /// Converts driver samples to `f32`, as many as both slices hold.
    pub(crate) fn read(self, from: &[u8], to: &mut [f32]) {
        let big = self.big_endian;
        match self.encoding {
            Encoding::I16 => decode(from, to, big, |b| {
                f32::from(i16::from_le_bytes(b)) / scale(16) as f32
            }),
            Encoding::I24 => decode(from, to, big, |[a, b, c]| {
                (i32::from_le_bytes([0, a, b, c]) >> 8) as f32 / scale(24) as f32
            }),
            Encoding::I32 { bits } => {
                let unused = 32 - bits;
                decode(from, to, big, |b| {
                    // Drops whatever a driver leaves above the valid bits.
                    let value = (i32::from_le_bytes(b) << unused) >> unused;
                    (f64::from(value) / scale(bits)) as f32
                });
            }
            Encoding::F32 => decode(from, to, big, f32::from_le_bytes),
            Encoding::F64 => decode(from, to, big, |b| f64::from_le_bytes(b) as f32),
        }
    }

    /// Converts `f32` samples to the driver's type, as many as both slices hold.
    pub(crate) fn write(self, from: &[f32], to: &mut [u8]) {
        let big = self.big_endian;
        match self.encoding {
            Encoding::I16 => encode(from, to, big, |x| (quantise(x, 16) as i16).to_le_bytes()),
            Encoding::I24 => encode(from, to, big, |x| {
                let [a, b, c, _] = quantise(x, 24).to_le_bytes();
                [a, b, c]
            }),
            Encoding::I32 { bits } => encode(from, to, big, |x| quantise(x, bits).to_le_bytes()),
            Encoding::F32 => encode(from, to, big, f32::to_le_bytes),
            Encoding::F64 => encode(from, to, big, |x| f64::from(x).to_le_bytes()),
        }
    }
}

/// The factor between a full-scale float and an integer of `bits` bits.
fn scale(bits: u32) -> f64 {
    f64::from(1_u32 << (bits - 1))
}

fn quantise(x: f32, bits: u32) -> i32 {
    let scale = scale(bits);
    // The cast turns NaN into 0.
    (f64::from(x) * scale)
        .round_ties_even()
        .clamp(-scale, scale - 1.0) as i32
}

fn decode<const N: usize>(
    from: &[u8],
    to: &mut [f32],
    big_endian: bool,
    convert: impl Fn([u8; N]) -> f32,
) {
    for (bytes, sample) in from.as_chunks::<N>().0.iter().zip(to) {
        let mut bytes = *bytes;
        if big_endian {
            bytes.reverse();
        }
        *sample = convert(bytes);
    }
}

fn encode<const N: usize>(
    from: &[f32],
    to: &mut [u8],
    big_endian: bool,
    convert: impl Fn(f32) -> [u8; N],
) {
    for (bytes, sample) in to.as_chunks_mut::<N>().0.iter_mut().zip(from) {
        *bytes = convert(*sample);
        if big_endian {
            bytes.reverse();
        }
    }
}
