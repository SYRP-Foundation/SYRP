// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B5: a sine and a noise burst written at each quality decode back with the frame count
//! written and a signal-to-noise ratio at least what the rustdoc of `quality_options` records
//! (measured on Linux x86-64; the check allows 1 dB below, for other platforms' float rounding).

mod common;

use common::*;
use syrp_format_api::Metadata;

/// SNR in dB per quality index: 1 kHz sine, then the noise burst (see `quality_options`).
const SNR: [(f64, f64); 12] = [
    (28.7, 1.8),
    (31.7, 2.4),
    (34.9, 3.3),
    (36.5, 4.0),
    (36.3, 4.4),
    (38.6, 5.0),
    (41.1, 6.6),
    (41.3, 13.2),
    (41.1, 14.2),
    (41.0, 15.9),
    (41.1, 19.3),
    (39.9, 29.4),
];

#[test]
fn b5_every_quality_decodes_with_the_written_length_and_recorded_snr() {
    let (rate, frames) = (44_100.0, 44_100);
    for (q, (sine_db, noise_db)) in SNR.into_iter().enumerate() {
        for (data, want) in [
            (sine(rate, frames), sine_db),
            (noise_burst(frames, 4000), noise_db),
        ] {
            let bytes = write_ogg(
                rate,
                std::slice::from_ref(&data),
                Some(q as u32),
                Metadata::new(),
            )
            .unwrap();
            let mut r = open(bytes).unwrap();
            assert_eq!(r.length(), frames as u64, "quality {q}");
            let got = read(&mut *r, 0, frames).unwrap();
            let db = snr_db(&data, &got);
            assert!(
                db >= want - 1.0,
                "quality {q}: {db:.1} dB, recorded {want} dB"
            );
        }
    }
}

#[test]
fn b5_the_default_quality_keeps_a_1_khz_sine_above_30_db() {
    let data = sine(44_100.0, 44_100);
    let bytes = write_ogg(44_100.0, std::slice::from_ref(&data), None, Metadata::new()).unwrap();
    let got = read(&mut *open(bytes).unwrap(), 0, 44_100).unwrap();
    assert!(snr_db(&data, &got) >= 30.0);
}
