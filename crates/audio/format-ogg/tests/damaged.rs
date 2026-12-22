// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B5: damaged streams never panic and never allocate more than the input justifies. This
//! file has its own test binary because it replaces the global allocator to count bytes.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use common::*;
use proptest::prelude::*;
use syrp_format_api::{Metadata, MetadataItem, Tag};

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

struct Counting;

// SAFETY: every call is forwarded unchanged to the system allocator, which upholds the
// `GlobalAlloc` contract; the counters only observe sizes.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let live = LIVE.fetch_add(l.size(), Relaxed) + l.size();
        PEAK.fetch_max(live, Relaxed);
        // SAFETY: `l` is the layout the caller passed, whose contract `System` upholds.
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        // SAFETY: `p` and `l` come from a matching `alloc` call, as the caller guarantees.
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// What a decoder may hold beyond a multiple of the input: the setup tables and one decoded page.
/// The largest figure seen over 600 cases of 25 KB inputs was 1.8 MB.
const FIXED: usize = 16 << 20;

/// Recomputes every page's checksum, so a damaged payload reaches the decoder.
fn reseal(bytes: &mut [u8]) {
    let mut at = 0;
    while at + 27 <= bytes.len() && &bytes[at..at + 4] == b"OggS" {
        let n = usize::from(bytes[at + 26]);
        let Some(table) = bytes.get(at + 27..at + 27 + n) else {
            return;
        };
        let end = at + 27 + n + table.iter().map(|&b| usize::from(b)).sum::<usize>();
        if end > bytes.len() {
            return;
        }
        bytes[at + 22..at + 26].fill(0);
        let crc = bytes[at..end].iter().fold(0u32, |mut c, &b| {
            c ^= u32::from(b) << 24;
            for _ in 0..8 {
                c = if c >> 31 == 1 {
                    (c << 1) ^ 0x04C1_1DB7
                } else {
                    c << 1
                };
            }
            c
        });
        bytes[at + 22..at + 26].copy_from_slice(&crc.to_le_bytes());
        at = end;
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

    #[test]
    fn b5_damaged_streams_never_panic_or_over_allocate(
        flips in prop::collection::vec((any::<prop::sample::Index>(), 1u8..), 0..6),
        keep in any::<prop::sample::Index>(),
        sealed in any::<bool>(),
        start in 0i64..30_000,
    ) {
        let mut meta = Metadata::new();
        meta.push(MetadataItem::Tag(Tag::Title, "t".into()));
        let data = vec![sine(44_100.0, 30_000), noise_burst(30_000, 1000)];
        let mut bytes = write_ogg(44_100.0, &data, Some(5), meta).unwrap();
        for (at, mask) in flips {
            let i = at.index(bytes.len());
            bytes[i] ^= mask;
        }
        if sealed {
            reseal(&mut bytes);
        }
        let keep = keep.index(bytes.len() + 1);
        if keep < bytes.len() && !sealed {
            bytes.truncate(keep);
        }
        let len = bytes.len();
        PEAK.store(LIVE.load(Relaxed), Relaxed);
        let base = LIVE.load(Relaxed);
        if let Ok(mut r) = open(bytes) {
            let _ = read(&mut *r, start, 4000);
            let _ = read(&mut *r, 0, 30_000);
        }
        let used = PEAK.load(Relaxed).saturating_sub(base);
        prop_assert!(used <= FIXED + 64 * len, "{used} bytes for {len} input bytes");
    }
}
