// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B4: damaged streams never panic, and opening and reading one never allocates more than the
//! input justifies. This binary holds a single test, so the counting allocator sees one thread.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};

use common::*;
use proptest::prelude::*;

struct Counting;
static LIVE: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);

// SAFETY: every method forwards to `System` with the caller's layout and pointer, so the
// `GlobalAlloc` contract is `System`'s own; the counters are only bookkeeping.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        // SAFETY: `l` comes from the caller under `GlobalAlloc`'s contract.
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            let n = l.size() as isize;
            PEAK.fetch_max(LIVE.fetch_add(n, Relaxed) + n, Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size() as isize, Relaxed);
        // SAFETY: `p` and `l` are the pair the caller got from `alloc`.
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// Opens `bytes` and reads everything in 1,000-frame blocks, ignoring errors.
fn exercise(bytes: Vec<u8>) {
    if let Ok(mut r) = open(bytes) {
        let len = r.length();
        let mut at = 0;
        while at < len {
            let n = 1000.min((len - at) as usize);
            if read_f32(&mut *r, at, n).is_err() {
                break;
            }
            at += n as u64;
        }
    }
}

fn streams() -> Vec<Vec<u8>> {
    let tagged = [
        id3v2(3, 300),
        STEREO_44K.to_vec(),
        vec![b'T', b'A', b'G'],
        vec![0; 125],
    ]
    .concat();
    vec![
        STEREO_44K.to_vec(),
        MONO_22K.to_vec(),
        MONO_8K.to_vec(),
        tagged,
        [
            xing_frame(V1_STEREO, b"Xing", 40),
            silent_frames(V1_STEREO, 40),
        ]
        .concat(),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn b4_damaged_streams_never_panic_or_over_allocate(
        which in 0usize..5,
        flips in proptest::collection::vec((any::<proptest::sample::Index>(), any::<u8>()), 0..12),
        cut in proptest::option::of(any::<proptest::sample::Index>()),
    ) {
        let mut bytes = streams().swap_remove(which);
        for (i, v) in flips {
            let at = i.index(bytes.len());
            bytes[at] ^= v | 1;
        }
        if let Some(c) = cut {
            bytes.truncate(c.index(bytes.len() + 1));
        }
        let len = bytes.len();
        exercise(streams().swap_remove(0)); // warm the decoder's one-time tables
        LIVE.store(0, Relaxed);
        PEAK.store(0, Relaxed);
        exercise(bytes);
        let peak = PEAK.load(Relaxed) as usize;
        prop_assert!(peak <= 32 * len + (1 << 20), "peak {peak} bytes for {len} input bytes");
    }
}
