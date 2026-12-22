// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.1-04 B4 to B6: the resampling source against ideal sines (the `resample` profile),
//! and block-size independence of whole source graphs.

use std::f64::consts::PI;

use proptest::prelude::*;
use syrp_audio_basics::AudioBuffer;
use syrp_audio_basics::iir::IirCoefficients;
use syrp_audio_basics::sources::*;
use syrp_error::Diagnostic;
use syrp_rt::{GuardedAllocator, no_alloc};

#[global_allocator]
static ALLOC: GuardedAllocator = GuardedAllocator;

const RATE: f64 = 48_000.0;

fn pull(source: &mut dyn AudioSource, channels: usize, sizes: &[usize]) -> AudioBuffer<f32> {
    let mut out = AudioBuffer::new(channels, sizes.iter().sum()).unwrap();
    out.as_block_mut().fill(9.0);
    no_alloc(|| {
        let mut start = 0;
        for &n in sizes {
            source.get_next_audio_block(&mut AudioSourceChannelInfo::new(
                out.as_block_mut(),
                start,
                n,
            ));
            start += n;
        }
    });
    out
}

/// A sine of `w` radians per frame, on channel 0; its negative on channel 1.
#[derive(Debug)]
struct Sine {
    w: f64,
    at: usize,
    prepared: Option<(usize, f64)>,
}

fn sine(w: f64) -> Sine {
    Sine {
        w,
        at: 0,
        prepared: None,
    }
}

impl AudioSource for Sine {
    fn prepare_to_play(&mut self, samples: usize, rate: f64) {
        self.prepared = Some((samples, rate));
    }
    fn release_resources(&mut self) {
        self.prepared = None;
    }
    fn get_next_audio_block(&mut self, info: &mut AudioSourceChannelInfo<'_>) {
        for ch in 0..info.channels() {
            let sign = if ch == 0 { 1.0 } else { -1.0 };
            for (i, y) in info.channel_mut(ch).iter_mut().enumerate() {
                *y = (sign * (self.w * (self.at + i) as f64).sin()) as f32;
            }
        }
        self.at += info.frames();
    }
}

fn resampled<S: AudioSource>(input: S, channels: usize, ratio: f64) -> ResamplingAudioSource<S> {
    let mut source = ResamplingAudioSource::new(input, channels).unwrap();
    source.set_resampling_ratio(ratio).unwrap();
    source.prepare_to_play(512, RATE);
    source
}

/// Output frames until the filters no longer see the silence before the input's start.
fn settled(ratio: f64) -> usize {
    (RESAMPLING_LOOK_AHEAD as f64 / ratio) as usize + 2
}

/// Gain in dB and signal-to-error ratio in dB of `out` against `sin(w * i)`, from `skip` on.
fn quality(out: &[f32], w: f64, skip: usize) -> (f64, f64) {
    let (mut signal, mut product, mut error) = (0.0, 0.0, 0.0);
    for (i, &y) in out.iter().enumerate().skip(skip) {
        let want = (w * i as f64).sin();
        signal += want * want;
        product += want * f64::from(y);
        error += (f64::from(y) - want).powi(2);
    }
    (
        20.0 * (product / signal).log10(),
        10.0 * (signal / error).log10(),
    )
}

#[test]
fn b4_pass_band_meets_the_resample_profile_without_delay() {
    for ratio in [0.25, 0.5, 0.918_75, 1.0, 1.088_435, 1.5, 2.0, 4.0, 7.5] {
        for part in [0.01, 0.1, 0.37, 0.6, 0.8] {
            // `part` of the lower Nyquist frequency, in radians per input frame.
            let w = PI * part / f64::max(ratio, 1.0);
            let skip = settled(ratio);
            let out = pull(&mut resampled(sine(w), 1, ratio), 1, &[skip + 4_000]);
            // Comparing with the undelayed sine also proves the alignment.
            let (gain, snr) = quality(out.channel(0), w * ratio, skip);
            assert!(gain.abs() < 0.01, "ratio {ratio}, {part}: gain {gain} dB");
            assert!(snr > 100.0, "ratio {ratio}, {part}: SNR {snr} dB");
        }
    }
}

#[test]
fn b4_input_that_would_alias_is_removed() {
    for ratio in [1.088_435, 1.5, 2.0, 4.0, 7.5, 16.0, 32.0] {
        for part in [0.0, 0.03, 0.4, 0.9] {
            // From the output's Nyquist frequency towards the input's.
            let w = PI / ratio + (PI - PI / ratio) * part;
            let skip = settled(ratio);
            let out = pull(&mut resampled(sine(w), 1, ratio), 1, &[skip + 600]);
            let peak = out.channel(0)[skip..]
                .iter()
                .fold(0.0, |m: f32, y| m.max(y.abs()));
            assert!(peak < 1.0e-5, "ratio {ratio}, {part}: {peak}");
        }
    }
}

#[test]
fn b4_ratio_one_passes_the_input_through() {
    let mut source = resampled(sine(0.3), 2, 1.0);
    let out = pull(&mut source, 4, &[1, 700, 3, 2_000]);
    let want = pull(&mut sine(0.3), 2, &[2_704]);
    assert_eq!(out.channel(0), want.channel(0));
    assert_eq!(out.channel(1), want.channel(1));
    assert_eq!(out.channel(2), &[0.0; 2_704]); // only two channels are resampled
    let ahead = source.input_mut().at - 2_704;
    assert!((RESAMPLING_LOOK_AHEAD..=RESAMPLING_LOOK_AHEAD + 2).contains(&ahead));
}

#[test]
fn b4_ratio_changes_do_not_click() {
    let w = 0.05;
    let mut source = resampled(sine(w), 1, 1.0);
    // Track the phase each output frame should have.
    let (mut out, mut want, mut at) = (Vec::new(), Vec::new(), 0.0);
    let ratios = [1.0, 1.7, 0.4, 1.000_1, 6.0, 3.0, 3.1, 0.9, 1.0, 12.0, 1.0];
    for (i, ratio) in ratios.into_iter().cycle().take(44).enumerate() {
        source.set_resampling_ratio(ratio).unwrap();
        // Short blocks change the ratio again before the low-pass has settled.
        let frames = if i < 22 { 300 } else { 5 };
        out.extend_from_slice(pull(&mut source, 1, &[frames]).channel(0));
        for _ in 0..frames {
            want.push((w * at).sin());
            // The step after a block's last frame still belongs to that block.
            at += ratio;
        }
    }
    for (i, (y, want)) in out.iter().zip(want).enumerate().skip(400) {
        assert!(
            (f64::from(*y) - want).abs() < 1.0e-4,
            "frame {i}: {y}, not {want}"
        );
    }
}

#[test]
fn b4_the_low_pass_fades_in_when_the_ratio_changes() {
    // Audible at ratio 1, but above the new Nyquist frequency at ratio 1.5.
    let w = 2.5;
    let mut source = resampled(sine(w), 1, 1.0);
    pull(&mut source, 1, &[600]);
    source.set_resampling_ratio(1.5).unwrap();
    let out = pull(&mut source, 1, &[200]);
    for (i, y) in out.channel(0).iter().enumerate() {
        // `out` starts one old step after the last frame, at input frame 600. The change
        // reaches the interpolator's centre 100 frames later and takes 64 frames.
        let at = 1.5 * i as f64;
        let level = 1.0 - ((at - 100.0) / 64.0).clamp(0.0, 1.0);
        let want = level * (w * (600.0 + at)).sin();
        assert!(
            (f64::from(*y) - want).abs() < 0.05,
            "frame {i}: {y}, not {want}"
        );
    }
}

#[test]
fn b4_flush_starts_anew_and_channels_do_not_mix() {
    let mut source = resampled(sine(0.2), 2, 1.3);
    let first = pull(&mut source, 2, &[900]);
    for (a, b) in first.channel(0).iter().zip(first.channel(1)) {
        assert_eq!(*a, -b);
    }
    source.input_mut().at = 0;
    no_alloc(|| source.flush_buffers());
    let again = pull(&mut source, 2, &[900]);
    assert_eq!(first.channel(0), again.channel(0));
    // Channels the output lacks keep their place in the stream.
    source.input_mut().at = 0;
    source.flush_buffers();
    assert_eq!(
        pull(&mut source, 1, &[450]).channel(0),
        &first.channel(0)[..450]
    );
    let rest = pull(&mut source, 2, &[450]);
    assert_eq!(rest.channel(1), &first.channel(1)[450..]);
}

#[test]
fn b4_input_is_prepared_for_its_own_rate_and_released() {
    let mut source = resampled(sine(0.1), 1, 0.5);
    assert_eq!(source.input_mut().prepared, Some((256, 24_000.0)));
    source.release_resources();
    assert_eq!(source.input_mut().prepared, None);
    assert_eq!(pull(&mut source, 1, &[9]).channel(0), &[0.0; 9]);
    source.prepare_to_play(usize::MAX, RATE);
    assert_eq!(source.input_mut().prepared.unwrap().1, 24_000.0);
    assert_ne!(pull(&mut source, 1, &[9]).channel(0), &[0.0; 9]);
}

#[test]
fn b4_extreme_ratios_and_no_channels_are_harmless() {
    for ratio in [f64::MIN_POSITIVE, 1.0e-9, 100.0, MAX_RESAMPLING_RATIO] {
        let mut source = resampled(sine(0.001), 1, ratio);
        let out = pull(&mut source, 1, &[1, 40, 300]);
        assert!(out.channel(0).iter().all(|y| y.abs() <= 1.001));
        // From the largest step to a small one, no input may go missing.
        source.set_resampling_ratio(0.5).unwrap();
        let before = source.input_mut().at;
        pull(&mut source, 1, &[100]);
        let read = source.input_mut().at - before;
        assert!(
            (48..=53 + ratio as usize).contains(&read),
            "{ratio}: {read}"
        );
    }
    let mut none = resampled(sine(0.1), 0, 2.0);
    assert_eq!(pull(&mut none, 1, &[9]).channel(0), &[0.0; 9]);
}

#[test]
fn b6_errors_are_coded_and_change_nothing() {
    let error = ResamplingAudioSource::new(sine(0.1), MAX_CHANNELS + 1).unwrap_err();
    assert_eq!(error.code().as_str(), "SYRP-AUDIO-0016");
    let mut source = resampled(sine(0.1), 1, 1.25);
    for bad in [0.0, -1.0, 256.1, f64::NAN, f64::INFINITY] {
        let error = source.set_resampling_ratio(bad).unwrap_err();
        assert_eq!(error.code().as_str(), "SYRP-AUDIO-0017");
        assert!(error.to_string().contains("above 0"));
    }
    assert_eq!(source.resampling_ratio(), 1.25);
}

fn noise() -> MemoryAudioSource {
    let mut b = AudioBuffer::new(2, 1_237).unwrap();
    let mut x = 1_u32;
    for c in 0..2 {
        for s in b.channel_mut(c) {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *s = (x >> 16) as f32 / 65_536.0 - 0.5;
        }
    }
    MemoryAudioSource::new(b, true)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(16))]

    #[test]
    fn b5_resampling_does_not_depend_on_block_sizes(
        sizes in prop::collection::vec(0_usize..1_100, 1..5),
        ratio in 0.05_f64..12.0,
    ) {
        // Stronger than the `resample` tolerance: the samples are identical.
        let whole = pull(&mut resampled(noise(), 2, ratio), 2, &[sizes.iter().sum()]);
        let parts = pull(&mut resampled(noise(), 2, ratio), 2, &sizes);
        for c in 0..2 {
            prop_assert_eq!(whole.channel(c), parts.channel(c));
        }
    }

    #[test]
    fn b5_a_graph_of_every_source_does_not_depend_on_block_sizes(
        sizes in prop::collection::vec(0_usize..700, 1..8),
    ) {
        let graph = || {
            let (inputs, mixer) = MixerAudioSource::new();
            let mut iir = IirFilterAudioSource::new(noise());
            iir.set_coefficients(IirCoefficients::make_low_pass(RATE, 2_000.0).unwrap());
            let mut remap = ChannelRemappingAudioSource::new(noise());
            remap.set_output_channel_mapping(0, 1);
            inputs.add_input_source(Box::new(iir));
            inputs.add_input_source(Box::new(remap));
            inputs.add_input_source(Box::new(ToneGeneratorAudioSource::new()));
            let mut resampler = ResamplingAudioSource::new(noise(), 2).unwrap();
            resampler.set_resampling_ratio(1.1).unwrap();
            inputs.add_input_source(Box::new(resampler));
            let mut top = ReverbAudioSource::new(mixer);
            top.prepare_to_play(128, RATE);
            top
        };
        let whole = pull(&mut graph(), 2, &[sizes.iter().sum()]);
        let parts = pull(&mut graph(), 2, &sizes);
        for c in 0..2 {
            prop_assert_eq!(whole.channel(c), parts.channel(c));
        }
    }
}
