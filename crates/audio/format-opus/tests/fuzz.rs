// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B5 (early): damaged streams never panic.

mod common;

use common::*;
use proptest::prelude::*;
use syrp_format_api::{AnyBlockMut, AudioFormat};
use syrp_format_opus::OpusAudioFormat;

/// Opens `bytes` and reads from a few places, whatever happens.
fn poke(bytes: Vec<u8>) {
    let Ok(mut r) = OpusAudioFormat::new().create_reader(Box::new(std::io::Cursor::new(bytes)))
    else {
        return;
    };
    let ch = r.spec().channel_count();
    for start in [0i64, 7_000, 25_000] {
        let mut data = vec![0f32; ch * 3000];
        let block = syrp_audio_api::AudioBlockMut::new(&mut data, ch, 3000, 3000).unwrap();
        let _ = r.read(AnyBlockMut::F32(block), start);
    }
}

fn stream() -> Vec<u8> {
    build(
        &[sine(440.0, 0.4, 30_000)],
        &Build {
            per_page: 8,
            ..Build::new(1)
        },
    )
    .bytes
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn b5_byte_flips_never_panic(flips in prop::collection::vec((0usize..4000, any::<u8>()), 1..8)) {
        let mut b = stream();
        let n = b.len();
        for (at, v) in flips {
            b[at % n] ^= v | 1;
        }
        poke(b);
    }

    #[test]
    fn b5_truncation_never_panics(cut in 0usize..100_000) {
        let mut b = stream();
        b.truncate(cut % (b.len() + 1));
        poke(b);
    }
}
