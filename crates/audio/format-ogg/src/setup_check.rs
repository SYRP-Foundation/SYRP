// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Size checks on a Vorbis setup header's codebooks (Vorbis I specification, section 3.2.1).
//!
//! `lewton` reserves memory from the counts in a codebook before it reads the data those counts
//! promise, so a damaged count of billions would abort the process instead of failing. These
//! checks walk the codebook section once, with checked arithmetic, and refuse what the header
//! cannot hold or what no real encoder writes.

/// The most entries all codebooks of one stream may declare together.
const MAX_ENTRIES: u64 = 1 << 22;
/// The most vectors values (entries times dimensions) one codebook's lookup table may expand to.
const MAX_LOOKUP: u64 = 1 << 22;

/// A little-endian bit reader over a packet, as the Vorbis bitstream packs fields.
struct Bits<'a> {
    data: &'a [u8],
    at: u64,
}

impl Bits<'_> {
    fn read(&mut self, n: u32) -> Option<u64> {
        self.skip(u64::from(n))?;
        let end = self.at;
        Some(
            (end - u64::from(n)..end)
                .enumerate()
                .fold(0, |v, (i, bit)| {
                    v | u64::from(self.data[(bit / 8) as usize] >> (bit % 8) & 1) << i
                }),
        )
    }

    fn skip(&mut self, n: u64) -> Option<()> {
        let end = self.at.checked_add(n)?;
        (end <= self.data.len() as u64 * 8).then(|| self.at = end)
    }
}

/// The largest `r` with `r` to the power `dims` at most `entries` (the specification's
/// `lookup1_values`).
fn lookup1_values(entries: u64, dims: u64) -> u64 {
    let fits = |r: u64| {
        u32::try_from(dims)
            .ok()
            .and_then(|d| r.checked_pow(d))
            .is_some_and(|p| p <= entries)
    };
    (0..=entries).take_while(|&r| fits(r)).last().unwrap_or(0)
}

/// Whether the codebook section of the setup header `packet` is consistent with its length and
/// within the limits above. Anything else about the header is left to `lewton`.
pub(crate) fn codebooks_fit(packet: &[u8]) -> bool {
    let mut bits = Bits {
        data: packet,
        at: 7 * 8,
    };
    let mut total = 0u64;
    let Some(count) = bits.read(8).map(|c| c + 1) else {
        return false;
    };
    for _ in 0..count {
        let (Some(sync), Some(dims), Some(entries), Some(ordered)) =
            (bits.read(24), bits.read(16), bits.read(24), bits.read(1))
        else {
            return false;
        };
        total += entries;
        if sync != 0x56_43_42 || dims == 0 || total > MAX_ENTRIES {
            return false;
        }
        let lengths = if ordered == 1 {
            let mut entry = 0;
            bits.read(5).is_some()
                && std::iter::from_fn(|| {
                    (entry < entries).then(|| {
                        let width = 64 - (entries - entry).leading_zeros();
                        bits.read(width).map(|n| entry += n)
                    })
                })
                .all(|step| step.is_some())
                && entry == entries
        } else {
            let Some(sparse) = bits.read(1) else {
                return false;
            };
            (0..entries).all(|_| match sparse {
                0 => bits.read(5).is_some(),
                _ => bits
                    .read(1)
                    .is_some_and(|used| used == 0 || bits.read(5).is_some()),
            })
        };
        let Some(lookup) = bits.read(4) else {
            return false;
        };
        if !lengths || lookup > 2 {
            return false;
        }
        if lookup != 0 {
            let Some(value_bits) = bits
                .read(32)
                .and(bits.read(32))
                .and(bits.read(4))
                .map(|b| b + 1)
            else {
                return false;
            };
            let values = if lookup == 1 {
                lookup1_values(entries, dims)
            } else {
                entries * dims
            };
            if entries * dims > MAX_LOOKUP
                || bits.read(1).is_none()
                || bits.skip(values * value_bits).is_none()
            {
                return false;
            }
        }
    }
    true
}
