// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Moving channels in and out of lane packs.

use syrp_dsp_core::{DspError, DspSample, ProcessContext};
use syrp_simd::Sample;

/// Frames packed at a time, on the stack.
const CHUNK: usize = 32;

/// Copies a non-replacing input to the output, then runs `f` over the output's first
/// `S::LANES` channels in place, in order, with channel `c` in lane `c` (unused lanes hold
/// zeros and are discarded). One-lane samples run on the channel itself; packs go through a
/// stack buffer, so `f` may be called several times per block. Never allocates.
#[inline(always)]
pub(crate) fn process_in_lanes<S: DspSample>(
    ctx: &mut ProcessContext<'_, S>,
    mut f: impl FnMut(&mut [S]),
) {
    process_groups(ctx, 1, |_, samples| f(samples));
}

/// [`process_in_lanes`] for `groups` packs of channels: `f` also gets the group, and channel
/// `c` is lane `c % LANES` of group `c / LANES`. Channels beyond the last group only pass
/// from the input to the output.
#[inline(always)]
pub(crate) fn process_groups<S: DspSample>(
    ctx: &mut ProcessContext<'_, S>,
    groups: usize,
    mut f: impl FnMut(usize, &mut [S]),
) {
    ctx.copy_input_to_output();
    let mut out = ctx.output_block();
    debug_assert!(
        out.channels() <= groups * S::LANES,
        "block has {} channels, the filter room for {}",
        out.channels(),
        groups * S::LANES
    );
    let channels = out.channels().min(groups * S::LANES);
    let mut packs = [S::default(); CHUNK];
    for group in 0..channels.div_ceil(S::LANES) {
        let first = group * S::LANES;
        if let Some(samples) = S::scalar_slice_mut(out.channel_mut(first)) {
            f(group, samples);
            continue;
        }
        let used = (channels - first).min(S::LANES);
        let frames = out.frames();
        let mut start = 0;
        while start < frames {
            let len = (frames - start).min(CHUNK);
            let packs = &mut packs[..len];
            for (t, pack) in packs.iter_mut().enumerate() {
                *pack = S::from_fn(|l| {
                    if l < used {
                        out.channel(first + l)[start + t]
                    } else {
                        S::Element::zero()
                    }
                });
            }
            f(group, packs);
            for l in 0..used {
                let channel = &mut out.channel_mut(first + l)[start..start + len];
                for (sample, pack) in channel.iter_mut().zip(packs.iter()) {
                    *sample = pack.extract(l);
                }
            }
            start += len;
        }
    }
}

/// One copy of `state` per pack of `S::LANES` channels.
pub(crate) fn per_group<S: DspSample, T: Clone>(
    channels: usize,
    state: T,
) -> Result<Vec<T>, DspError> {
    let groups = channels.div_ceil(S::LANES);
    let mut states = Vec::new();
    states
        .try_reserve_exact(groups)
        .map_err(|_| DspError::cannot_allocate("filter state per channel", groups))?;
    states.resize(groups, state);
    Ok(states)
}

/// Filter memories smaller than this (-400 dBFS) are snapped to zero at the end of a block,
/// long before `f32` arithmetic reaches denormals.
const SNAP_BELOW: f64 = 1e-20;

/// Sets every lane of every state variable below [`SNAP_BELOW`] to zero.
#[inline(always)]
pub(crate) fn snap_to_zero<S: DspSample<Element: syrp_dsp_core::DspFloat>>(state: &mut [S]) {
    let limit = S::splat(syrp_dsp_core::DspFloat::from_f64(SNAP_BELOW));
    for s in state {
        *s = S::select(s.abs().simd_lt(limit), S::zero(), *s);
    }
}
