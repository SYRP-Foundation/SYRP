// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2: seeks equal one long read, exactly (same decoder), on real encoder output.

mod common;

use common::*;
use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn b2_seeks_to_random_positions_equal_one_long_read(
        file in 0usize..3,
        picks in proptest::collection::vec((0.0f64..1.0, 1usize..3000), 1..6),
    ) {
        let bytes = [STEREO_44K, MONO_22K, MONO_8K][file].to_vec();
        let mut whole = open(bytes.clone()).unwrap();
        let len = whole.length() as usize;
        let reference = read_f32(&mut *whole, 0, len).unwrap();
        let mut r = open(bytes).unwrap();
        for (at, n) in picks {
            let start = ((len - 1) as f64 * at) as usize;
            let n = n.min(len - start);
            let got = read_f32(&mut *r, start as u64, n).unwrap();
            for (ch, g) in got.iter().enumerate() {
                prop_assert_eq!(&g[..], &reference[ch][start..start + n]);
            }
        }
    }
}
