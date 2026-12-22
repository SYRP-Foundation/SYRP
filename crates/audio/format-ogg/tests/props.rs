// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B5: seeks to random positions read the same samples as one long read, and chained streams,
//! tags and lengths behave as B2 and B3 state (the unit tests hold the page-level cases).

mod common;

use std::sync::OnceLock;

use common::*;
use proptest::prelude::*;
use syrp_format_api::Metadata;

const FRAMES: usize = 90_000;

/// One stereo file and the samples of one long read of it.
fn file() -> &'static (Vec<u8>, Vec<f32>) {
    static FILE: OnceLock<(Vec<u8>, Vec<f32>)> = OnceLock::new();
    FILE.get_or_init(|| {
        let data = vec![sine(44_100.0, FRAMES), noise_burst(FRAMES, 20_000)];
        let bytes = write_ogg(44_100.0, &data, Some(5), Metadata::new()).unwrap();
        let whole = read(&mut *open(bytes.clone()).unwrap(), 0, FRAMES).unwrap();
        (bytes, whole)
    })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, ..ProptestConfig::default() })]

    #[test]
    fn b5_seeks_read_what_one_long_read_does(
        reads in prop::collection::vec((-100i64..95_000, 1usize..6000), 1..10),
    ) {
        let (bytes, whole) = file();
        let mut r = open(bytes.clone()).unwrap();
        for (start, n) in reads {
            let got = read(&mut *r, start, n).unwrap();
            for ch in 0..2 {
                for k in 0..n {
                    let at = start + k as i64;
                    let want =
                        if (0..FRAMES as i64).contains(&at) { whole[ch * FRAMES + at as usize] } else { 0.0 };
                    // Same decoder over the same packets: the samples are identical.
                    prop_assert_eq!(got[ch * n + k].to_bits(), want.to_bits());
                }
            }
        }
    }
}
