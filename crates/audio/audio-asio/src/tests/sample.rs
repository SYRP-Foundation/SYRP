// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3: every sample type converts both ways, exactly on its grid.

use crate::sample::{Encoding, SampleType};

fn read(ty: SampleType, bytes: &[u8]) -> Vec<f32> {
    let mut out = vec![9.0; bytes.len() / ty.bytes()];
    ty.read(bytes, &mut out);
    out
}

fn write(ty: SampleType, samples: &[f32]) -> Vec<u8> {
    let mut out = vec![0xAA; samples.len() * ty.bytes()];
    ty.write(samples, &mut out);
    out
}

/// Both byte orders of `encoding`.
fn orders(encoding: Encoding) -> [SampleType; 2] {
    [false, true].map(|big_endian| SampleType {
        encoding,
        big_endian,
    })
}

/// The little-endian bytes of `value`, in the order `ty` stores them.
fn stored(ty: SampleType, value: i32) -> Vec<u8> {
    let mut bytes = value.to_le_bytes()[..ty.bytes()].to_vec();
    if ty.big_endian {
        bytes.reverse();
    }
    bytes
}

const INTEGERS: [(Encoding, u32); 7] = [
    (Encoding::I16, 16),
    (Encoding::I24, 24),
    (Encoding::I32 { bits: 32 }, 32),
    (Encoding::I32 { bits: 24 }, 24),
    (Encoding::I32 { bits: 20 }, 20),
    (Encoding::I32 { bits: 18 }, 18),
    (Encoding::I32 { bits: 16 }, 16),
];

#[test]
fn b3_integers_convert_both_ways_exactly() {
    for (encoding, bits) in INTEGERS {
        let max = i32::MAX >> (32 - bits);
        let min = i32::MIN >> (32 - bits);
        // f32 holds 24 significant bits, so 32-bit values are tested on that coarser grid.
        let step = if bits == 32 { 256 } else { 1 };
        let near = (-300..300).map(|k| k * step);
        // About 5,000 values from one end of the range to the other.
        let stride = ((i64::from(max) - i64::from(min)) / 5_000 / i64::from(step)).max(1);
        let spread = (i64::from(min)..=i64::from(max))
            .step_by((stride * i64::from(step)) as usize)
            .map(|value| value as i32);
        let ends = [min, min + step, max - (step - 1)];
        for ty in orders(encoding) {
            for value in near.clone().chain(spread.clone()).chain(ends) {
                let bytes = stored(ty, value);
                let expected = (f64::from(value) / 2_f64.powi(bits as i32 - 1)) as f32;
                assert_eq!(read(ty, &bytes), [expected], "{ty:?} {value}");
                assert_eq!(write(ty, &[expected]), bytes, "{ty:?} {value}");
            }
        }
    }
}

#[test]
fn b3_known_bytes_for_each_layout() {
    let half = |encoding, big_endian| {
        let ty = SampleType {
            encoding,
            big_endian,
        };
        write(ty, &[0.5])
    };
    assert_eq!(half(Encoding::I16, false), [0x00, 0x40]);
    assert_eq!(half(Encoding::I16, true), [0x40, 0x00]);
    assert_eq!(half(Encoding::I24, false), [0x00, 0x00, 0x40]);
    assert_eq!(half(Encoding::I24, true), [0x40, 0x00, 0x00]);
    assert_eq!(half(Encoding::I32 { bits: 32 }, true), [0x40, 0, 0, 0]);
    // The valid bits are the low ones.
    assert_eq!(half(Encoding::I32 { bits: 16 }, true), [0, 0, 0x40, 0]);
    assert_eq!(half(Encoding::I32 { bits: 18 }, true), [0, 1, 0, 0]);
    assert_eq!(half(Encoding::I32 { bits: 20 }, true), [0, 4, 0, 0]);
    assert_eq!(half(Encoding::I32 { bits: 24 }, true), [0, 0x40, 0, 0]);
    assert_eq!(half(Encoding::F32, true), 0.5_f32.to_be_bytes());
    assert_eq!(half(Encoding::F64, false), 0.5_f64.to_le_bytes());
}

#[test]
fn b3_floats_convert_both_ways_exactly() {
    let samples = [0.0, -0.0, 1.0, -1.0, 0.1, 1.5, f32::MIN_POSITIVE, 1e-30];
    for encoding in [Encoding::F32, Encoding::F64] {
        for ty in orders(encoding) {
            let back = read(ty, &write(ty, &samples));
            assert_eq!(back.map_bits(), samples.to_vec().map_bits(), "{ty:?}");
        }
    }
}

trait MapBits {
    fn map_bits(self) -> Vec<u32>;
}

impl MapBits for Vec<f32> {
    fn map_bits(self) -> Vec<u32> {
        self.into_iter().map(f32::to_bits).collect()
    }
}

#[test]
fn b3_writing_an_integer_clamps_and_rounds_to_nearest() {
    for (encoding, bits) in INTEGERS {
        let max = i32::MAX >> (32 - bits);
        let min = i32::MIN >> (32 - bits);
        for ty in orders(encoding) {
            let out = |x| write(ty, &[x]);
            assert_eq!(out(1.0), stored(ty, max));
            assert_eq!(out(7.0), stored(ty, max));
            assert_eq!(out(f32::INFINITY), stored(ty, max));
            assert_eq!(out(-1.0), stored(ty, min));
            assert_eq!(out(f32::NEG_INFINITY), stored(ty, min));
            assert_eq!(out(f32::NAN), stored(ty, 0));
            let unit = 2_f32.powi(1 - bits as i32);
            assert_eq!(out(1.75 * unit), stored(ty, 2));
            assert_eq!(out(-1.25 * unit), stored(ty, -1));
        }
    }
}

#[test]
fn b3_bits_above_a_containers_valid_ones_are_ignored() {
    let ty = SampleType {
        encoding: Encoding::I32 { bits: 16 },
        big_endian: false,
    };
    assert_eq!(read(ty, &0x7FFF_C000_u32.to_le_bytes()), [-0.5]);
}
