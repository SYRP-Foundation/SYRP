// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The Opus packet table of contents (RFC 6716 section 3.1), enough to know a packet's length
//! in samples without decoding it.

/// The longest packet duration RFC 6716 allows, in samples at 48 kHz (120 ms).
pub(crate) const MAX_SAMPLES: u32 = 5760;

/// The duration of the packet in samples at 48 kHz, or `None` if its table of contents is
/// impossible: empty, a frame count of zero, or more than 120 ms in all.
pub(crate) fn samples(packet: &[u8]) -> Option<u32> {
    let toc = *packet.first()?;
    let config = toc >> 3;
    let frame: u32 = match config {
        0..=11 => [480, 960, 1920, 2880][usize::from(config & 3)],
        12..=15 => [480, 960][usize::from(config & 1)],
        _ => [120, 240, 480, 960][usize::from(config & 3)],
    };
    let frames = match toc & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => u32::from(*packet.get(1)? & 0x3F),
    };
    let total = frame.checked_mul(frames)?;
    (frames > 0 && total <= MAX_SAMPLES).then_some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b2_toc_durations_follow_rfc_6716() {
        // Config 31 (CELT fullband 20 ms), code 0: one 960-sample frame.
        assert_eq!(samples(&[31 << 3]), Some(960));
        // Config 0 (SILK narrowband 10 ms), code 1: two frames.
        assert_eq!(samples(&[1]), Some(960));
        // Config 28 (CELT 2.5 ms), code 3 with 48 frames: 120 ms.
        assert_eq!(samples(&[28 << 3 | 3, 48]), Some(5760));
        // 49 frames is over 120 ms; zero frames, a missing count and an empty packet are invalid.
        assert_eq!(samples(&[28 << 3 | 3, 49]), None);
        assert_eq!(samples(&[28 << 3 | 3, 0]), None);
        assert_eq!(samples(&[28 << 3 | 3]), None);
        assert_eq!(samples(&[]), None);
        // Hybrid 20 ms (config 13) and a SILK 60 ms (config 3) frame.
        assert_eq!(samples(&[13 << 3]), Some(960));
        assert_eq!(samples(&[3 << 3]), Some(2880));
    }
}
