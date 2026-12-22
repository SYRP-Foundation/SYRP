// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B5: a seek lands where a long read would be.

mod common;

use common::*;
use proptest::prelude::*;

const N: usize = 40_000;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn b5_random_seeks_agree_with_a_long_read(
        starts in prop::collection::vec(0usize..N - 1500, 1..6),
        per_page in 1usize..20,
    ) {
        let pcm = [sine(440.0, 0.4, N), sine(660.0, 0.3, N)];
        let built = build(&pcm, &Build { per_page, ..Build::new(2) });
        let mut long = reader(built.bytes.clone());
        let all = read(&mut *long, 0, N);
        let mut r = reader(built.bytes);
        for start in starts {
            let got = read(&mut *r, start as i64, 1500);
            for c in 0..2 {
                let db = snr(&all[c][start..start + 1500], &got[c]);
                prop_assert!(db > 20.0, "start {} ch {}: {} dB", start, c, db);
            }
        }
    }
}

/// The case that failed CI once at 19.7 dB with 80 ms of pre-roll.
#[test]
fn b5_reseek_after_a_forward_read_converges() {
    let pcm = [sine(440.0, 0.4, N), sine(660.0, 0.3, N)];
    let built = build(
        &pcm,
        &Build {
            per_page: 1,
            ..Build::new(2)
        },
    );
    let mut long = reader(built.bytes.clone());
    let all = read(&mut *long, 0, N);
    let mut r = reader(built.bytes);
    for start in [4909usize, 5448, 30_000, 10_000] {
        let got = read(&mut *r, start as i64, 1500);
        for c in 0..2 {
            let db = snr(&all[c][start..start + 1500], &got[c]);
            assert!(db > 40.0, "start {start} ch {c}: {db} dB");
        }
    }
}
