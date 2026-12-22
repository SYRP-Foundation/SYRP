// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Min-centre-max scaling between the value widths of MIDI 1.0 and MIDI 2.0.

/// The low `bits` bits set, for `bits` of 1 to 32.
const fn mask(bits: u32) -> u32 {
    u32::MAX >> (32 - bits)
}

/// Limits a bit width to the 1 to 32 that a `u32` can hold.
const fn width(bits: u32) -> u32 {
    match bits {
        0 => 1,
        1..=32 => bits,
        _ => 32,
    }
}

/// Widens `value` from `source_bits` to `dest_bits` so that the minimum, the centre
/// (`1 << (source_bits - 1)`) and the maximum map exactly onto the wider range's own.
///
/// Values up to the centre are shifted. Above it, the bits below the top one are repeated
/// into the new low bits, which spreads the upper half evenly up to the maximum.
/// [`scale_down`] is the exact inverse.
///
/// Total, so it can never panic: bits of `value` above `source_bits` are ignored, widths are
/// limited to 1 to 32, and a `dest_bits` that is not wider returns the value unchanged. A
/// one-bit source has no centre, so 1 becomes the maximum.
/// ```
/// use syrp_midi_utils::ump::scale_up;
/// assert_eq!(scale_up(0, 7, 16), 0);
/// assert_eq!(scale_up(64, 7, 16), 0x8000);
/// assert_eq!(scale_up(127, 7, 16), 0xFFFF);
/// ```
#[must_use]
pub const fn scale_up(value: u32, source_bits: u32, dest_bits: u32) -> u32 {
    let (source, dest) = (width(source_bits), width(dest_bits));
    let value = value & mask(source);
    if dest <= source {
        return value;
    }
    if source == 1 {
        return if value == 0 { 0 } else { mask(dest) };
    }
    // The number of new low bits still to fill.
    let mut unfilled = dest - source;
    let mut out = value << unfilled;
    if value <= 1 << (source - 1) {
        return out;
    }
    let pattern_bits = source - 1;
    let pattern = value & mask(pattern_bits);
    while unfilled >= pattern_bits {
        unfilled -= pattern_bits;
        out |= pattern << unfilled;
    }
    out | (pattern >> (pattern_bits - unfilled))
}

/// Narrows `value` from `source_bits` to `dest_bits` by dropping its low bits, which keeps
/// the minimum, the centre and the maximum exact.
///
/// Total like [`scale_up`]: bits above `source_bits` are ignored, widths are limited to 1 to
/// 32, and a `dest_bits` that is not narrower returns the value unchanged.
/// ```
/// use syrp_midi_utils::ump::{scale_down, scale_up};
/// assert_eq!(scale_down(0x8000_0000, 32, 14), 0x2000);
/// assert_eq!(scale_down(scale_up(9999, 14, 32), 32, 14), 9999);
/// ```
#[must_use]
pub const fn scale_down(value: u32, source_bits: u32, dest_bits: u32) -> u32 {
    let (source, dest) = (width(source_bits), width(dest_bits));
    let value = value & mask(source);
    value >> source.saturating_sub(dest)
}
