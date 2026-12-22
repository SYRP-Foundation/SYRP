//! What a device offers, worked out from raw HAL properties.

use syrp_device_api::ChannelMask;

use crate::hal::{Direction, Hal, HalResult, ObjectId};

/// The rates offered inside a continuous nominal-rate range, besides its two ends.
const COMMON_RATES: [f64; 15] = [
    8_000.0, 11_025.0, 16_000.0, 22_050.0, 32_000.0, 44_100.0, 48_000.0, 88_200.0, 96_000.0,
    176_400.0, 192_000.0, 352_800.0, 384_000.0, 705_600.0, 768_000.0,
];

/// Ascending rates without duplicates: both ends of every range, and the common rates inside it.
pub(crate) fn rates(ranges: &[(f64, f64)]) -> Vec<f64> {
    let mut out: Vec<f64> = Vec::new();
    for &(lo, hi) in ranges {
        out.extend([lo, hi]);
        out.extend(COMMON_RATES.iter().filter(|r| (lo..=hi).contains(*r)));
    }
    out.retain(|r| r.is_finite() && *r > 0.0);
    out.sort_by(f64::total_cmp);
    out.dedup();
    out
}

/// Ascending buffer sizes: both ends of the range and every power of two inside it.
pub(crate) fn buffer_sizes((lo, hi): (u32, u32)) -> Vec<u32> {
    let lo = lo.max(1);
    if hi < lo {
        return Vec::new();
    }
    let mut out = vec![lo, hi];
    out.extend(
        (0..u32::BITS)
            .map(|b| 1 << b)
            .filter(|s| (lo..=hi).contains(s)),
    );
    out.sort_unstable();
    out.dedup();
    out
}

/// The device object behind each side: the same one twice, unless this is a duplex pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Sides {
    pub(crate) input: ObjectId,
    pub(crate) output: ObjectId,
}

impl Sides {
    pub(crate) fn of(self, side: Direction) -> ObjectId {
        match side {
            Direction::Input => self.input,
            Direction::Output => self.output,
        }
    }

    /// The rates both devices offer.
    pub(crate) fn rates(self, hal: &dyn Hal) -> HalResult<Vec<f64>> {
        let mut shared = rates(&hal.rate_ranges(self.output)?);
        let input = rates(&hal.rate_ranges(self.input)?);
        shared.retain(|r| input.contains(r));
        Ok(shared)
    }

    /// The buffer sizes in both devices' ranges.
    pub(crate) fn buffer_sizes(self, hal: &dyn Hal) -> HalResult<Vec<u32>> {
        let (a, b) = (
            hal.buffer_size_range(self.input)?,
            hal.buffer_size_range(self.output)?,
        );
        Ok(buffer_sizes((a.0.max(b.0), a.1.min(b.1))))
    }

    /// The larger of the devices' current buffer sizes.
    pub(crate) fn buffer_size(self, hal: &dyn Hal) -> HalResult<u32> {
        Ok(hal
            .buffer_size(self.input)?
            .max(hal.buffer_size(self.output)?))
    }
}

/// The channels on one side.
pub(crate) fn total_channels(hal: &dyn Hal, device: ObjectId, side: Direction) -> HalResult<u32> {
    let streams = hal.stream_channels(device, side)?;
    Ok(streams.iter().fold(0_u32, |a, c| a.saturating_add(*c)))
}

/// The channels on one side, at most what a [`ChannelMask`] can name.
pub(crate) fn channel_count(hal: &dyn Hal, device: ObjectId, side: Direction) -> HalResult<u32> {
    Ok(total_channels(hal, device, side)?.min(ChannelMask::MAX_CHANNELS))
}

/// One name per channel: the driver's, or `Input 1`, `Output 1` and so on where it gives none.
pub(crate) fn channel_names(
    hal: &dyn Hal,
    device: ObjectId,
    side: Direction,
) -> HalResult<Vec<String>> {
    let word = match side {
        Direction::Input => "Input",
        Direction::Output => "Output",
    };
    let name = |c| {
        hal.channel_name(device, side, c)
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| format!("{word} {}", c + 1))
    };
    Ok((0..channel_count(hal, device, side)?).map(name).collect())
}

/// Device latency, safety offset, the slowest stream's latency and `buffer` frames; 0 for a
/// side without channels.
pub(crate) fn latency(
    hal: &dyn Hal,
    device: ObjectId,
    side: Direction,
    buffer: u32,
) -> HalResult<u32> {
    if channel_count(hal, device, side)? == 0 {
        return Ok(0);
    }
    let stream = hal.stream_latencies(device, side)?.into_iter().max();
    Ok(hal
        .device_latency(device, side)?
        .saturating_add(hal.safety_offset(device, side)?)
        .saturating_add(stream.unwrap_or(0))
        .saturating_add(buffer))
}
