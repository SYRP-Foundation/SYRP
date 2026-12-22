// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.1-04 B1 and B2: the source traits and the simple sources. Every expected block is
//! computed here.

use proptest::prelude::*;
use syrp_audio_basics::AudioBuffer;
use syrp_audio_basics::sources::*;
use syrp_rt::{GuardedAllocator, no_alloc};

#[global_allocator]
static ALLOC: GuardedAllocator = GuardedAllocator;

const RATE: f64 = 48_000.0;

/// Channel `c`, frame `i` holds a distinct non-zero value.
fn ramp(channels: usize, frames: usize) -> AudioBuffer<f32> {
    let mut b = AudioBuffer::new(channels, frames).unwrap();
    for c in 0..channels {
        for (i, s) in b.channel_mut(c).iter_mut().enumerate() {
            *s = (c * 1000 + i + 1) as f32 / 4096.0;
        }
    }
    b
}

/// Prepares the source and pulls blocks of the given sizes into one buffer, without allocating.
fn pull(source: &mut dyn AudioSource, channels: usize, sizes: &[usize]) -> AudioBuffer<f32> {
    source.prepare_to_play(sizes.iter().copied().max().unwrap_or(1), RATE);
    pull_more(source, channels, sizes)
}

fn pull_more(source: &mut dyn AudioSource, channels: usize, sizes: &[usize]) -> AudioBuffer<f32> {
    let mut out = AudioBuffer::new(channels, sizes.iter().sum()).unwrap();
    // Stale content must not leak into the result.
    out.as_block_mut().fill(9.0);
    no_alloc(|| {
        let mut start = 0;
        for &n in sizes {
            let mut info = AudioSourceChannelInfo::new(out.as_block_mut(), start, n);
            source.get_next_audio_block(&mut info);
            start += n;
        }
    });
    out
}

fn assert_same(a: &AudioBuffer<f32>, b: &AudioBuffer<f32>) {
    assert_eq!((a.channels(), a.frames()), (b.channels(), b.frames()));
    for c in 0..a.channels() {
        assert_eq!(a.channel(c), b.channel(c), "channel {c}");
    }
}

#[test]
fn b1_only_the_active_region_is_filled() {
    let mut sources: Vec<Box<dyn AudioSource>> = vec![
        Box::new(MemoryAudioSource::new(ramp(2, 3), true)),
        Box::new(ToneGeneratorAudioSource::new()),
    ];
    for source in &mut sources {
        source.prepare_to_play(16, RATE);
        let mut out = AudioBuffer::new(3, 16).unwrap();
        out.as_block_mut().fill(9.0);
        source.get_next_audio_block(&mut AudioSourceChannelInfo::new(out.as_block_mut(), 5, 7));
        for c in 0..3 {
            let ch = out.channel(c);
            assert!(ch[..5].iter().chain(&ch[12..]).all(|&s| s == 9.0));
            assert!(ch[5..12].iter().all(|&s| s != 9.0));
        }
    }
}

#[test]
fn b1_channel_info_slices_clears_and_checks_its_region() {
    let mut b = ramp(2, 8);
    let whole = ramp(2, 8);
    let mut info = AudioSourceChannelInfo::new(b.as_block_mut(), 2, 5);
    assert_eq!(
        (info.channels(), info.start_frame(), info.frames()),
        (2, 2, 5)
    );
    assert_eq!(info.channel(1), &whole.channel(1)[2..7]);
    let mut part = info.slice(1..3);
    assert_eq!(part.channel(0), &whole.channel(0)[3..5]);
    part.clear_active_region();
    for c in 0..2 {
        assert_eq!(b.channel(c)[..3], whole.channel(c)[..3]);
        assert_eq!(b.channel(c)[3..5], [0.0; 2]);
        assert_eq!(b.channel(c)[5..], whole.channel(c)[5..]);
    }
    for (start, frames) in [(9, 0), (0, 9), (4, 5), (1, usize::MAX)] {
        let mut b = ramp(1, 8);
        let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = AudioSourceChannelInfo::new(b.as_block_mut(), start, frames);
        }));
        assert!(made.is_err(), "{start} + {frames}");
    }
}

#[test]
#[should_panic(expected = "outside an active region")]
fn b1_a_slice_cannot_leave_the_active_region() {
    let mut b = ramp(1, 8);
    let _ = AudioSourceChannelInfo::new(b.as_block_mut(), 0, 4).slice(2..5);
}

#[test]
fn b1_boxed_sources_forward_every_call() {
    struct Fixed;
    impl AudioSource for Fixed {
        fn prepare_to_play(&mut self, _: usize, _: f64) {}
        fn release_resources(&mut self) {}
        fn get_next_audio_block(&mut self, info: &mut AudioSourceChannelInfo<'_>) {
            info.clear_active_region();
        }
    }
    impl PositionableAudioSource for Fixed {
        fn set_next_read_position(&mut self, _: i64) {}
        fn next_read_position(&self) -> i64 {
            0
        }
        fn total_length(&self) -> i64 {
            1
        }
        fn is_looping(&self) -> bool {
            false
        }
    }
    let mut fixed: Box<dyn PositionableAudioSource> = Box::new(Fixed);
    fixed.set_looping(true); // The default implementation ignores it.
    assert!(!fixed.is_looping());

    let mut clip: Box<dyn PositionableAudioSource> =
        Box::new(MemoryAudioSource::new(ramp(1, 10), false));
    fn drive<S: PositionableAudioSource>(source: &mut S) {
        source.set_looping(true);
        source.set_next_read_position(12);
        assert!(source.is_looping());
        assert_eq!(
            (source.next_read_position(), source.total_length()),
            (12, 10)
        );
        let out = pull(source, 1, &[3]);
        assert_eq!(out.channel(0), &ramp(1, 10).channel(0)[2..5]);
        source.release_resources();
    }
    drive(&mut clip);

    // A release reaches the boxed source: the generator falls silent.
    let mut tone: Box<dyn AudioSource> = Box::new(ToneGeneratorAudioSource::new());
    assert_ne!(pull(&mut tone, 1, &[8]).channel(0)[1], 0.0);
    AudioSource::release_resources(&mut tone);
    assert_eq!(pull_more(&mut tone, 1, &[8]).channel(0), &[0.0; 8]);
}

#[test]
fn b2_memory_plays_once_then_silence() {
    let clip = ramp(2, 100);
    let mut source = MemoryAudioSource::new(clip.clone(), false);
    let out = pull(&mut source, 3, &[64, 64]);
    for c in 0..2 {
        assert_eq!(out.channel(c)[..100], *clip.channel(c));
        assert_eq!(out.channel(c)[100..], [0.0; 28]);
    }
    assert_eq!(out.channel(2), &[0.0; 128]); // the clip has no third channel
    assert_eq!(source.next_read_position(), 100); // it stops at the end
}

#[test]
fn b2_memory_seeks_loops_and_accepts_any_position() {
    let clip = ramp(1, 10);
    let at = |i: i64| clip.channel(0)[i.rem_euclid(10) as usize];
    for start in [-13, -3, 0, 7, 10, 25, i64::MIN, i64::MAX] {
        let mut looped = MemoryAudioSource::new(clip.clone(), true);
        looped.set_next_read_position(start);
        let first = start.rem_euclid(10);
        assert_eq!(looped.next_read_position(), start);
        let out = pull(&mut looped, 1, &[25]);
        for (i, y) in out.channel(0).iter().enumerate() {
            assert_eq!(*y, at(first + i as i64), "loop from {start}, frame {i}");
        }
        let mut once = MemoryAudioSource::new(clip.clone(), false);
        once.set_next_read_position(start);
        assert_eq!(once.next_read_position(), start);
        let out = pull(&mut once, 1, &[25]);
        for (i, y) in out.channel(0).iter().enumerate() {
            let p = start.saturating_add(i as i64);
            let want = if (0..10).contains(&p) { at(p) } else { 0.0 };
            assert_eq!(*y, want, "once from {start}, frame {i}");
        }
        // Positions count up to the end, and one past it stays put.
        let end = start.max(start.saturating_add(25).min(10));
        assert_eq!(once.next_read_position(), end);
    }
    // A loop keeps counting; leaving it wraps, so the clip plays on to its end.
    let mut source = MemoryAudioSource::new(clip.clone(), true);
    for position in [4, 8, 12, 16] {
        pull(&mut source, 1, &[4]);
        assert_eq!(source.next_read_position(), position);
    }
    source.set_looping(false);
    assert_eq!(source.next_read_position(), 6);
    let out = pull(&mut source, 1, &[6]);
    assert_eq!(out.channel(0)[..4], clip.channel(0)[6..]);
    assert_eq!(out.channel(0)[4..], [0.0; 2]);
    // An empty clip is only silence.
    let mut empty = MemoryAudioSource::new(AudioBuffer::new(1, 0).unwrap(), true);
    assert_eq!(pull(&mut empty, 1, &[9]).channel(0), &[0.0; 9]);
}

#[test]
fn b2_tone_is_a_sine_on_every_channel() {
    assert_eq!((DEFAULT_FREQUENCY, DEFAULT_AMPLITUDE), (1_000.0, 0.5)); // as JUCE 9.0.4
    let sine = |i: usize, f: f64, a: f64| a * (std::f64::consts::TAU * f * i as f64 / RATE).sin();
    let mut tone = ToneGeneratorAudioSource::default();
    let out = pull(&mut tone, 3, &[480]);
    for (i, y) in out.channel(0).iter().enumerate() {
        let want = sine(i, DEFAULT_FREQUENCY, DEFAULT_AMPLITUDE.into());
        assert!((f64::from(*y) - want).abs() < 2e-7);
    }
    assert_eq!(out.channel(0), out.channel(1));
    assert_eq!(out.channel(0), out.channel(2));

    tone.set_amplitude(0.8);
    tone.set_frequency(997.0);
    let out = pull(&mut tone, 1, &[RATE as usize]); // preparing restarts the phase
    for (i, y) in out.channel(0).iter().enumerate() {
        assert!((f64::from(*y) - sine(i, 997.0, 0.8)).abs() < 2e-7);
    }
}

#[test]
fn b2_tone_frequency_changes_keep_the_phase() {
    let mut tone = ToneGeneratorAudioSource::new();
    tone.set_amplitude(1.0);
    tone.set_frequency(100.0);
    let before = pull(&mut tone, 1, &[77]);
    tone.set_frequency(300.0);
    let after = pull_more(&mut tone, 1, &[200]);
    let largest_step = std::f32::consts::TAU * 300.0 / RATE as f32;
    let joined = [before.channel(0), after.channel(0)].concat();
    assert!(
        joined
            .windows(2)
            .all(|w| (w[1] - w[0]).abs() <= largest_step)
    );
    for bad in [f64::NAN, f64::INFINITY] {
        tone.set_frequency(bad);
        assert!(
            pull_more(&mut tone, 1, &[4])
                .channel(0)
                .iter()
                .all(|y| y.is_finite())
        );
    }
    // Unprepared, or prepared with a nonsense rate, it is silent. Without channels, time passes.
    for rate in [0.0, -1.0, f64::NAN] {
        let mut tone = ToneGeneratorAudioSource::new();
        tone.prepare_to_play(8, rate);
        assert_eq!(pull_more(&mut tone, 1, &[8]).channel(0), &[0.0; 8]);
    }
    let mut skipped = ToneGeneratorAudioSource::new();
    let mut heard = ToneGeneratorAudioSource::new();
    pull(&mut skipped, 0, &[50]);
    pull(&mut heard, 1, &[50]);
    assert_same(
        &pull_more(&mut skipped, 1, &[9]),
        &pull_more(&mut heard, 1, &[9]),
    );
}

fn block_sizes() -> impl Strategy<Value = Vec<usize>> {
    prop::collection::vec(0_usize..200, 1..12)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn b2_output_does_not_depend_on_block_sizes(sizes in block_sizes(), looping: bool) {
        let mut sources: [Box<dyn PositionedReset>; 2] = [
            Box::new(MemoryAudioSource::new(ramp(2, 333), looping)),
            Box::new(ToneGeneratorAudioSource::new()),
        ];
        for source in &mut sources {
            source.rewind();
            let whole = pull(source, 2, &[sizes.iter().sum()]);
            source.rewind();
            assert_same(&pull(source, 2, &sizes), &whole);
        }
    }
}

/// Lets the block-size test restart any source.
trait PositionedReset: AudioSource {
    fn rewind(&mut self);
}
impl PositionedReset for MemoryAudioSource {
    fn rewind(&mut self) {
        self.set_next_read_position(0);
    }
}
impl PositionedReset for ToneGeneratorAudioSource {
    fn rewind(&mut self) {}
}
