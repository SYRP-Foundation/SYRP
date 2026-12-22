//! What a device offers, worked out from raw HAL properties.

use syrp_device_api::ChannelMask;

use crate::hal::{Direction, Hal, HalResult, ObjectId};

/// The channels on one side, at most what a [`ChannelMask`] can name.
pub(crate) fn channel_count(hal: &dyn Hal, device: ObjectId, side: Direction) -> HalResult<u32> {
    let streams = hal.stream_channels(device, side)?;
    let total = streams.iter().fold(0_u32, |a, c| a.saturating_add(*c));
    Ok(total.min(ChannelMask::MAX_CHANNELS))
}
