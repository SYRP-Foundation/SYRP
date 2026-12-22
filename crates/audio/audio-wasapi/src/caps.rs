// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Which sample rates and buffer sizes an endpoint offers in each mode.

use std::collections::BTreeSet;

use crate::endpoint::{Endpoint, Flow};
use crate::format::{Encoding, WireFormat, hns_to_frames};
use crate::{WasapiError, WasapiErrorKind, WasapiMode};

/// Rates offered in the shared modes beside the mix rate, through the engine's converter.
/// Windows does not document the converter's limits; this list is Syrp's choice.
pub(crate) const SHARED_RATES: [u32; 6] = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000];

/// Rates an endpoint is asked about in exclusive mode. Syrp's choice.
pub(crate) const EXCLUSIVE_RATES: [u32; 11] = [
    8_000, 16_000, 32_000, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 352_800, 384_000,
];

/// Between the shortest and longest exclusive period, sizes are offered in steps of this many
/// frames: 128 bytes of 16-bit stereo. Syrp's choice.
const EXCLUSIVE_STEP: u32 = 32;

/// The most buffer sizes one device lists, whatever range a driver reports.
const MAX_SIZES: usize = 1_024;

/// The rates and buffer sizes a device offers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Offer {
    /// Ascending, no duplicates.
    pub(crate) rates: Vec<u32>,
    /// Ascending, no duplicates. Every size is valid at every rate.
    pub(crate) sizes: Vec<u32>,
}

impl Offer {
    /// What a capture endpoint offering `self` and a render endpoint offering `output` can do
    /// together. A shared capture stream runs at its own period, so only the render sizes
    /// count there; in the other modes both streams run at the size.
    pub(crate) fn common(mut self, output: &Offer, mode: WasapiMode) -> Offer {
        self.rates.retain(|r| output.rates.contains(r));
        if mode == WasapiMode::Shared {
            self.sizes.clone_from(&output.sizes);
        } else {
            self.sizes.retain(|s| output.sizes.contains(s));
        }
        self
    }
}

/// What an endpoint is and offers in one mode, read once when the device is created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Capabilities {
    pub(crate) flow: Flow,
    pub(crate) mix: WireFormat,
    pub(crate) offer: Offer,
}

impl Capabilities {
    pub(crate) fn query(endpoint: &impl Endpoint, mode: WasapiMode) -> Result<Self, WasapiError> {
        let mix = endpoint.mix_format()?;
        let (rates, sizes) = match mode {
            WasapiMode::Shared => {
                let p = endpoint.device_periods()?;
                let sizes = [p.minimum, p.default].map(|hns| hns_to_frames(hns, mix.rate));
                (shared_rates(mix.rate), sizes.into())
            }
            WasapiMode::SharedLowLatency => {
                let p = endpoint.engine_periods(&mix)?;
                let step = p.fundamental.max(1);
                let first = p.minimum.div_ceil(step).saturating_mul(step);
                let mut sizes: BTreeSet<u32> = (first..=p.maximum)
                    .step_by(step as usize)
                    .take(MAX_SIZES)
                    .collect();
                sizes.insert(p.default);
                (shared_rates(mix.rate), sizes)
            }
            WasapiMode::Exclusive => {
                let rates = exclusive_rates(endpoint, &mix)?;
                let p = endpoint.device_periods()?;
                let at = |hns| rates.iter().map(move |&r| hns_to_frames(hns, r));
                let mut sizes: BTreeSet<u32> = at(p.minimum).chain(at(p.default)).collect();
                if let (Some(&lo), Some(&hi)) = (sizes.first(), sizes.last()) {
                    let steps = (lo.div_ceil(EXCLUSIVE_STEP)..=hi / EXCLUSIVE_STEP).take(MAX_SIZES);
                    sizes.extend(steps.map(|n| n * EXCLUSIVE_STEP));
                }
                (rates, sizes)
            }
        };
        Ok(Capabilities {
            flow: endpoint.flow()?,
            mix,
            offer: Offer {
                rates,
                sizes: sizes.into_iter().filter(|&s| s > 0).collect(),
            },
        })
    }
}

fn shared_rates(mix: u32) -> Vec<u32> {
    let rates: BTreeSet<u32> = SHARED_RATES.into_iter().chain([mix]).collect();
    rates.into_iter().collect()
}

/// The rates at which the endpoint takes any encoding. Empty when the user has turned
/// exclusive mode off or another app holds the endpoint, so the device can still be created.
fn exclusive_rates(endpoint: &impl Endpoint, mix: &WireFormat) -> Result<Vec<u32>, WasapiError> {
    let candidates: BTreeSet<u32> = EXCLUSIVE_RATES.into_iter().chain([mix.rate]).collect();
    let mut rates = Vec::new();
    for rate in candidates {
        match exclusive_format(endpoint, mix, rate) {
            Ok(found) => rates.extend(found.map(|f| f.rate)),
            Err(e) => match e.kind() {
                WasapiErrorKind::ExclusiveModeNotAllowed | WasapiErrorKind::DeviceInUse => {
                    return Ok(Vec::new());
                }
                _ => return Err(e),
            },
        }
    }
    Ok(rates)
}

/// The first format of the preference order the endpoint accepts at `rate`, with the mix
/// format's channels.
pub(crate) fn exclusive_format(
    endpoint: &impl Endpoint,
    mix: &WireFormat,
    rate: u32,
) -> Result<Option<WireFormat>, WasapiError> {
    for encoding in Encoding::PREFERENCE {
        let format = mix.with(encoding, rate);
        if endpoint.accepts_exclusive(&format)? {
            return Ok(Some(format));
        }
    }
    Ok(None)
}
