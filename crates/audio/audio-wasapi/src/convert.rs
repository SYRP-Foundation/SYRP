// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Conversion between interleaved wire samples and planar `f32` blocks. Runs on the audio
//! thread: nothing here allocates.

use syrp_audio_api::{AudioBlock, AudioBlockMut};

use crate::format::{Encoding, WireFormat};

/// Writes `block` to `wire`. Channel `k` of the block goes to wire channel `active[k]`; the
/// other wire channels are silent. `wire` holds exactly `block.frames()` frames.
pub(crate) fn encode(
    block: &AudioBlock<'_, f32>,
    active: &[u16],
    format: &WireFormat,
    wire: &mut [u8],
) {
    wire.fill(0);
    match format.encoding {
        Encoding::F32 => encode_as(block, active, format, wire, f32::to_le_bytes),
        Encoding::I32 => encode_as(block, active, format, wire, |x| to_int(x, 32).to_le_bytes()),
        Encoding::I24In32 => encode_as(block, active, format, wire, |x| {
            (to_int(x, 24) << 8).to_le_bytes()
        }),
        Encoding::I24 => encode_as(block, active, format, wire, |x| {
            let [a, b, c, _] = to_int(x, 24).to_le_bytes();
            [a, b, c]
        }),
        Encoding::I16 => encode_as(block, active, format, wire, |x| {
            (to_int(x, 16) as i16).to_le_bytes()
        }),
    }
}

/// Reads `wire` into `block`: the reverse of [`encode`].
pub(crate) fn decode(
    wire: &[u8],
    format: &WireFormat,
    active: &[u16],
    block: &mut AudioBlockMut<'_, f32>,
) {
    match format.encoding {
        Encoding::F32 => decode_as(wire, format, active, block, f32::from_le_bytes),
        Encoding::I32 => decode_as(wire, format, active, block, |b| {
            to_float(i32::from_le_bytes(b))
        }),
        // The container's low byte is padding; whatever it holds is far below 24 bits.
        Encoding::I24In32 => decode_as(wire, format, active, block, |[_, b, c, d]| {
            to_float(i32::from_le_bytes([0, b, c, d]))
        }),
        Encoding::I24 => decode_as(wire, format, active, block, |[a, b, c]| {
            to_float(i32::from_le_bytes([0, a, b, c]))
        }),
        Encoding::I16 => decode_as(wire, format, active, block, |[a, b]| {
            to_float(i32::from_le_bytes([0, 0, a, b]))
        }),
    }
}

/// `x` scaled to a signed integer of `bits` bits, rounded and clipped. NaN becomes 0.
fn to_int(x: f32, bits: u32) -> i32 {
    let scale = f64::from(1u32 << (bits - 1));
    (f64::from(x) * scale).round().clamp(-scale, scale - 1.0) as i32
}

/// A sample in the top bits of an `i32`, as a float in -1 to 1.
fn to_float(x: i32) -> f32 {
    (f64::from(x) / f64::from(1u32 << 31)) as f32
}

fn encode_as<const N: usize>(
    block: &AudioBlock<'_, f32>,
    active: &[u16],
    format: &WireFormat,
    wire: &mut [u8],
    sample: impl Fn(f32) -> [u8; N],
) {
    let frame = usize::from(format.channels) * N;
    for (k, &channel) in active.iter().enumerate() {
        let at = usize::from(channel) * N;
        for (out, &x) in wire.chunks_exact_mut(frame).zip(block.channel(k)) {
            out[at..at + N].copy_from_slice(&sample(x));
        }
    }
}

fn decode_as<const N: usize>(
    wire: &[u8],
    format: &WireFormat,
    active: &[u16],
    block: &mut AudioBlockMut<'_, f32>,
    sample: impl Fn([u8; N]) -> f32,
) {
    let frame = usize::from(format.channels) * N;
    for (k, &channel) in active.iter().enumerate() {
        let at = usize::from(channel) * N;
        for (bytes, x) in wire.chunks_exact(frame).zip(block.channel_mut(k)) {
            let mut raw = [0; N];
            raw.copy_from_slice(&bytes[at..at + N]);
            *x = sample(raw);
        }
    }
}
