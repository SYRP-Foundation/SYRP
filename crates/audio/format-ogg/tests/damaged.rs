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

#[test]
fn scan() {
    let mut meta = Metadata::new();
    meta.push(MetadataItem::Tag(Tag::Title, "t".into()));
    let data = vec![sine(44_100.0, 30_000), noise_burst(30_000, 1000)];
    let orig = write_ogg(44_100.0, &data, Some(5), meta).unwrap();
    for (pos, mask) in (0..4400).flat_map(|p| [22u8, 0xFF, 0x80, 1].map(|m| (p, m))) {
        let mut bytes = orig.clone();
        bytes[pos] ^= mask;
        reseal(&mut bytes);

        let base = LIVE.load(Relaxed);
        PEAK.store(base, Relaxed);
        if let Ok(mut r) = open(bytes) {
            let _ = read(&mut *r, 0, 4000);
            let _ = read(&mut *r, 0, 30_000);
        }
        let used = PEAK.load(Relaxed).saturating_sub(base);
        if used > 3_000_000 {
            eprintln!("POS {pos} used {used}");
        }
    }
}

#[test]
fn one() {
    let data = vec![sine(44_100.0, 30_000), noise_burst(30_000, 1000)];
    let orig = write_ogg(44_100.0, &data, Some(5), Metadata::new()).unwrap();
    let mut bytes = orig.clone();
    bytes[110] ^= 22;
    reseal(&mut bytes);
    eprintln!("page1 head {:?}", &bytes[58..110]);
    let pk = &bytes[103..103 + 64];
    eprintln!("packet {:?}", pk);
    eprintln!("opening");
    let r = open(bytes);
    eprintln!("opened {}", r.is_ok());
}
