// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2 and B3: what a device offers, and how a setup is negotiated.

use syrp_audio_basics::convert::SampleFormat;

use super::mock::{Mock, Sim, only};
use crate::AlsaError;
use crate::negotiate::{self, StreamConfig, buffer_sizes, channel_count, sample_rates};
use crate::pcm::{Direction, FORMATS, HwCaps, Pcm as _};

fn configure(
    sim: Sim,
    channels: u32,
    rate: u32,
    period: u32,
) -> (Result<StreamConfig, AlsaError>, Sim) {
    let mock = Mock::new(None, Some(sim));
    let mut pcm = mock.pcm(Direction::Playback);
    let caps = pcm.caps().unwrap();
    let config = negotiate::configure(&mut pcm, &caps, channels, rate, period);
    drop(pcm);
    let sim = mock.world().playback.take().unwrap();
    (config, sim)
}

fn caps() -> HwCaps {
    Sim::default().caps
}

#[test]
fn b2_rates_and_sizes_come_from_the_hardware_ranges() {
    let mut usb = caps();
    usb.rates = vec![44_100, 48_000, 96_000];
    usb.period = (100, 1_000);
    assert_eq!(sample_rates(&[&usb]), [44_100.0, 48_000.0, 96_000.0]);
    assert_eq!(buffer_sizes(&[&usb]), [128, 256, 512]);
    // Both directions of a device have to accept a value.
    let mut mic = caps();
    mic.rates = vec![16_000, 48_000];
    mic.period = (256, 4_096);
    assert_eq!(sample_rates(&[&usb, &mic]), [48_000.0]);
    assert_eq!(buffer_sizes(&[&usb, &mic]), [256, 512]);
    assert!(sample_rates(&[]).is_empty() && buffer_sizes(&[]).is_empty());
}

#[test]
fn b2_unusual_ranges_offer_their_ends() {
    let mut odd = caps();
    (odd.rates, odd.rate, odd.period) = (Vec::new(), (12_345, 12_345), (130, 200));
    assert_eq!(sample_rates(&[&odd]), [12_345.0]);
    assert_eq!(buffer_sizes(&[&odd]), [130, 200]);
    let mut apart = odd.clone();
    (apart.rate, apart.period) = ((20_000, 30_000), (300, 400));
    assert!(sample_rates(&[&odd, &apart]).is_empty());
    assert!(buffer_sizes(&[&odd, &apart]).is_empty());
}

#[test]
fn b2_unbounded_plugin_channel_counts_show_as_stereo_syrp_choice() {
    let count = |min, max| {
        let mut c = caps();
        c.channels = (min, max);
        channel_count(&c)
    };
    assert_eq!((count(1, 10_000), count(6, 10_000)), (2, 6));
    assert_eq!((count(2, 8), count(1, 256)), (8, 256));
}

#[test]
fn b3_formats_are_tried_best_first() {
    for (i, format) in FORMATS.into_iter().enumerate() {
        let mut sim = Sim::default();
        sim.caps.formats = FORMATS[i..].to_vec();
        let (config, _) = configure(sim, 2, 48_000, 256);
        assert_eq!(config.unwrap().format, format);
    }
    let (config, _) = configure(
        Sim {
            caps: HwCaps {
                formats: vec![],
                ..caps()
            },
            ..Sim::default()
        },
        2,
        48_000,
        256,
    );
    assert_eq!(config, Err(AlsaError::Unsupported { errno: -22 }));
}

#[test]
fn b3_a_changed_rate_or_period_is_refused() {
    let mut fixed = Sim::default();
    fixed.caps.rate = (48_000, 48_000);
    assert!(configure(fixed.clone(), 2, 48_000, 256).0.is_ok());
    assert!(matches!(
        configure(fixed, 2, 44_100, 256).0,
        Err(AlsaError::Unsupported { .. })
    ));
    let stepped = Sim {
        period_step: 48,
        ..Sim::default()
    };
    assert!(configure(stepped.clone(), 2, 48_000, 480).0.is_ok());
    assert!(matches!(
        configure(stepped, 2, 48_000, 256).0,
        Err(AlsaError::Unsupported { .. })
    ));
}

#[test]
fn b3_missing_channel_counts_fall_back_to_the_next_larger() {
    let mut sim = only(SampleFormat::Int32);
    sim.caps.channels = (2, 8);
    sim.refused_channels = vec![3, 4, 5, 6, 7];
    let (config, sim) = configure(sim, 3, 48_000, 256);
    assert_eq!(config.unwrap().channels, 8);
    let tried: Vec<u32> = sim.requests.iter().map(|r| r.channels).collect();
    assert_eq!(tried, [3, 4, 5, 6, 7, 8]);
    // Fewer than the hardware's minimum opens the minimum.
    let mut sim = Sim::default();
    sim.caps.channels = (2, 2);
    assert_eq!(configure(sim, 1, 48_000, 256).0.unwrap().channels, 2);
}

#[test]
fn b3_period_count_is_two_or_three_below_256_frames_syrp_choice() {
    let periods = |sim: Sim, period| {
        let (config, sim) = configure(sim, 2, 48_000, period);
        (sim.requests[0].periods, config.map(|c| c.buffer / c.period))
    };
    assert_eq!(periods(Sim::default(), 64), (3, Ok(3)));
    assert_eq!(periods(Sim::default(), 255), (3, Ok(3)));
    assert_eq!(periods(Sim::default(), 256), (2, Ok(2)));
    // The driver may insist on more, but one period cannot be double-buffered.
    let four = Sim {
        min_periods: 4,
        ..Sim::default()
    };
    assert_eq!(periods(four, 256), (2, Ok(4)));
    let one = Sim {
        min_periods: 1,
        max_periods: 1,
        ..Sim::default()
    };
    assert!(periods(one, 256).1.is_err());
}
