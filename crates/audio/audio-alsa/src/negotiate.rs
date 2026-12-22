// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Setup negotiation: which channel counts, rates and buffer sizes a device offers, and how a
//! requested setup becomes hardware and software parameters.

use syrp_audio_basics::convert::SampleFormat;
use syrp_device_api::ChannelMask;

use crate::AlsaError;
use crate::pcm::{Errno, FORMATS, HwCaps, HwRequest, Pcm};

/// A configured PCM: rate in Hz, sizes in frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StreamConfig {
    pub format: SampleFormat,
    pub channels: u32,
    pub period: u32,
    pub buffer: u32,
}

/// How many periods to ask for: two are enough at larger sizes; below 256 frames a third
/// covers late wake-ups. The driver's nearest value is used as long as it is at least two.
pub(crate) const fn period_count(period: u32) -> u32 {
    if period < 256 { 3 } else { 2 }
}

/// The channel count to show for a PCM. Plugins that convert accept any count up to
/// thousands; those are shown as stereo, or as their minimum when that is higher.
pub(crate) fn channel_count(caps: &HwCaps) -> u32 {
    let (min, max) = caps.channels;
    if max > ChannelMask::MAX_CHANNELS {
        min.clamp(2, ChannelMask::MAX_CHANNELS)
    } else {
        max
    }
}

/// Rates every given PCM accepts, ascending; the range's ends when no usual rate fits.
pub(crate) fn sample_rates(caps: &[&HwCaps]) -> Vec<f64> {
    let Some((first, rest)) = caps.split_first() else {
        return Vec::new();
    };
    let common = |rate: &u32| rest.iter().all(|c| c.rates.contains(rate));
    let usual: Vec<u32> = first.rates.iter().copied().filter(common).collect();
    let rates = if usual.is_empty() {
        overlap(caps.iter().map(|c| c.rate))
    } else {
        usual
    };
    rates.into_iter().map(f64::from).collect()
}

/// Powers of two from 16 to 8192 frames that every given PCM accepts as a period, ascending;
/// the range's ends when none fits.
pub(crate) fn buffer_sizes(caps: &[&HwCaps]) -> Vec<u32> {
    let fits = |size: &u32| {
        caps.iter()
            .all(|c| (c.period.0..=c.period.1).contains(size))
    };
    let usual: Vec<u32> = (4..=13).map(|n| 1 << n).filter(fits).collect();
    if usual.is_empty() || caps.is_empty() {
        overlap(caps.iter().map(|c| c.period))
    } else {
        usual
    }
}

/// The one or two ends of what all `ranges` have in common.
fn overlap(ranges: impl Iterator<Item = (u32, u32)>) -> Vec<u32> {
    let common = ranges.reduce(|a, b| (a.0.max(b.0), a.1.min(b.1)));
    match common {
        Some((min, max)) if min == max => vec![min],
        Some((min, max)) if min < max => vec![min, max],
        _ => Vec::new(),
    }
}

/// Configures `pcm` for at least `channels` channels at exactly `rate` and `period`.
///
/// Tries the smallest channel count first (hardware often has gaps, such as 2 or 8 only), and
/// for each the formats from best to worst, and takes the first the driver grants unchanged.
///
/// # Errors
/// `Unsupported` with the last refusal's errno when nothing matches; `Gone` if the card went.
pub(crate) fn configure<P: Pcm>(
    pcm: &mut P,
    caps: &HwCaps,
    channels: u32,
    rate: u32,
    period: u32,
) -> Result<StreamConfig, AlsaError> {
    let mut last = Errno::INVAL;
    let first = channels.max(caps.channels.0).max(1);
    let end = caps.channels.1.min(ChannelMask::MAX_CHANNELS);
    for channels in first..=end {
        for format in FORMATS.into_iter().filter(|f| caps.formats.contains(f)) {
            let request = HwRequest {
                format,
                channels,
                rate,
                period,
                periods: period_count(period),
            };
            let actual = match pcm.set_hw(&request) {
                Ok(actual) => actual,
                Err(e) if e.is_gone() => return Err(AlsaError::configuring(e)),
                Err(e) => {
                    last = e;
                    continue;
                }
            };
            let exact = actual.rate == rate && actual.period == period;
            if !exact || actual.buffer / 2 < period {
                continue;
            }
            pcm.set_sw(period, actual.buffer)
                .map_err(AlsaError::configuring)?;
            return Ok(StreamConfig {
                format,
                channels,
                period,
                buffer: actual.buffer,
            });
        }
    }
    Err(AlsaError::configuring(last))
}
