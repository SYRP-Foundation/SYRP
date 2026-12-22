// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! What a driver offers: channels, sample rates and buffer sizes.

use syrp_device_api::{AudioDeviceSetup, ChannelMask, DeviceError};

use crate::driver::{AsioDriver, BufferLimits, Channel, Direction};
use crate::error::{AsioError, AsioErrorKind};

/// The rates a driver is asked about. Syrp's choice: ASIO has no call that lists rates.
pub(crate) const CANDIDATE_RATES: [f64; 15] = [
    8_000.0, 11_025.0, 16_000.0, 22_050.0, 32_000.0, 44_100.0, 48_000.0, 88_200.0, 96_000.0,
    176_400.0, 192_000.0, 352_800.0, 384_000.0, 705_600.0, 768_000.0,
];

/// The largest buffer size listed, in frames. Syrp's choice: it bounds what a faulty driver can
/// make the backend allocate, and is far above any real driver's maximum.
pub(crate) const MAX_FRAMES: u32 = 65_536;

/// A driver's answers, read once when it is loaded.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Caps {
    pub(crate) inputs: Vec<Channel>,
    pub(crate) outputs: Vec<Channel>,
    pub(crate) rates: Vec<f64>,
    pub(crate) sizes: Vec<u32>,
    pub(crate) preferred_size: u32,
    pub(crate) latencies: (u32, u32),
}

impl Caps {
    /// Reads everything from an initialised driver.
    pub(crate) fn probe(driver: &mut dyn AsioDriver) -> Result<Self, AsioError> {
        let (inputs, outputs) = driver.channel_counts()?;
        let mut channels = |direction, count: u32| -> Result<Vec<Channel>, AsioError> {
            // A channel past the mask's range could never be opened.
            (0..count.min(ChannelMask::MAX_CHANNELS))
                .map(|index| driver.channel(direction, index))
                .collect()
        };
        let inputs = channels(Direction::Input, inputs)?;
        let outputs = channels(Direction::Output, outputs)?;
        let limits = driver.buffer_limits()?;
        let (sizes, preferred_size) = buffer_sizes(limits).ok_or(AsioError::new(
            AsioErrorKind::InvalidReport,
            "get buffer sizes",
        ))?;
        Ok(Caps {
            inputs,
            outputs,
            rates: CANDIDATE_RATES
                .into_iter()
                .filter(|rate| driver.supports_rate(*rate))
                .collect(),
            sizes,
            preferred_size,
            latencies: driver.latencies()?,
        })
    }

    /// Checks `setup` against the lists. A setup with no channels is refused too: a driver
    /// cannot run without a buffer.
    pub(crate) fn check(&self, setup: &AudioDeviceSetup) -> Result<(), AsioError> {
        let ok = self.rates.contains(&setup.sample_rate())
            && self.sizes.contains(&setup.buffer_size())
            && setup.inputs().span() as usize <= self.inputs.len()
            && setup.outputs().span() as usize <= self.outputs.len()
            && setup.inputs().count() + setup.outputs().count() > 0;
        if ok {
            Ok(())
        } else {
            Err(AsioError::contract(DeviceError::UnsupportedSetup, "open"))
        }
    }
}

/// The sizes `limits` allows, ascending, and the preferred one. `None` if the limits are
/// impossible.
///
/// - Granularity above 0: every step from the minimum to the maximum.
/// - Granularity -1: the minimum, doubled up to the maximum.
/// - Granularity 0, or another negative value: the minimum and the maximum.
///
/// The preferred size is always listed, even if it is off that grid.
pub(crate) fn buffer_sizes(limits: BufferLimits) -> Option<(Vec<u32>, u32)> {
    let min = u32::try_from(limits.min).ok().filter(|min| *min > 0)?;
    let max = u32::try_from(limits.max).ok()?.min(MAX_FRAMES);
    if min > max {
        return None;
    }
    let mut sizes: Vec<u32> = match limits.granularity {
        step @ 1.. => (min..=max).step_by(step as usize).collect(),
        -1 => std::iter::successors(Some(min), |size| Some(size * 2))
            .take_while(|size| *size <= max)
            .collect(),
        _ => vec![min, max],
    };
    let preferred = u32::try_from(limits.preferred)
        .ok()
        .filter(|size| (min..=max).contains(size))
        .unwrap_or(min);
    sizes.push(preferred);
    sizes.sort_unstable();
    sizes.dedup();
    Some((sizes, preferred))
}
