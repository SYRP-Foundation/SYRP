//! B5: the sampler.

mod common;

use common::{FakeReader, sample};
use proptest::prelude::*;
use syrp_audio_basics::AudioBuffer;
use syrp_audio_basics::control::AdsrParams;
use syrp_audio_basics::voice::{NoteStart, Voice, VoiceEvent, VoiceEventKind, VoiceSample};
use syrp_error::Diagnostic;
use syrp_format_api::FormatError;
use syrp_formats::{FormatsError, NoteSet, Sampler, SamplerSound, SamplerVoice};
use syrp_rt::{GuardedAllocator, no_alloc};
use syrp_simd::{F32x4, F32x8};

#[global_allocator]
static ALLOCATOR: GuardedAllocator = GuardedAllocator;

/// A sound of [`sample`]s at 48 kHz with root note 60.
fn sound(channels: u32, frames: u64, notes: NoteSet, attack: f32, release: f32) -> SamplerSound {
    let mut reader = FakeReader::new(channels, frames);
    SamplerSound::new("s", &mut reader, notes, 60, attack, release, 1e9).unwrap()
}

/// Renders `frames` frames in blocks of `block`.
fn render<S: VoiceSample>(
    sampler: &Sampler,
    outputs: usize,
    frames: usize,
    block: usize,
    events: &[VoiceEvent],
) -> AudioBuffer<f32> {
    let mut pool = sampler.pool::<S>(8).unwrap();
    pool.prepare(48_000.0, block, outputs).unwrap();
    let mut out = AudioBuffer::new(outputs, frames).unwrap();
    for start in (0..frames).step_by(block) {
        let end = (start + block).min(frames);
        let now: Vec<_> = events
            .iter()
            .filter(|e| (start..end).contains(&(e.offset() as usize)))
            .map(|e| VoiceEvent::new(e.offset() - start as u32, e.kind()))
            .collect();
        let part = out.as_block_mut().into_slice_frames(start..end);
        no_alloc(|| pool.render(part, &now));
    }
    out
}

/// Frame `i` of a voice without fades, by the documented rule.
fn reference(ch: usize, frames: u64, note: u8, i: usize) -> f32 {
    let position = i as f64 * ((f64::from(note) - 60.0) / 12.0).exp2();
    let at = position as u64;
    let value = |p| if p < frames { sample(ch, p) } else { 0.0 };
    if at >= frames {
        return 0.0;
    }
    value(at) + (value(at + 1) - value(at)) * (position - at as f64) as f32
}

/// The `f32-arith` profile: 4 ULP, or 1e-7 near zero.
fn close(a: f32, b: f32) -> bool {
    (a - b).abs() <= (4.0 * f32::EPSILON * a.abs().max(b.abs())).max(1e-7)
}

#[test]
fn b5_note_set_holds_128_notes() {
    let mut set: NoteSet = [0, 64, 127, 128, 255].into_iter().collect();
    assert_eq!(set.len(), 3);
    assert!(set.contains(0) && set.contains(64) && set.contains(127));
    assert!(!set.contains(1) && !set.contains(128) && !set.contains(255));
    set.insert(200);
    assert_eq!(set.len(), 3);
    assert_eq!(NoteSet::range(0..=127), NoteSet::all());
    assert!(NoteSet::empty().is_empty() && NoteSet::default() == NoteSet::empty());
}

#[test]
fn b5_a_sound_loads_at_most_max_seconds_and_two_channels() {
    for (seconds, frames) in [
        (0.01, 480),
        (1.0, 1000),
        (0.0, 0),
        (-1.0, 0),
        (f64::NAN, 0),
        (f64::INFINITY, 1000),
    ] {
        let mut reader = FakeReader::new(4, 1000);
        let s = SamplerSound::new("kick", &mut reader, NoteSet::all(), 36, 0.0, 0.0, seconds);
        let s = s.unwrap();
        assert_eq!((s.channels(), s.channel(1).len()), (2, frames), "{seconds}");
        assert_eq!(
            (s.name(), s.root_note(), s.sample_rate()),
            ("kick", 36, 48_000.0)
        );
        assert!((0..frames).all(|i| s.channel(1)[i] == sample(1, i as u64)));
    }
}

#[test]
fn b5_loading_failures_are_coded() {
    let mut broken =
        FakeReader::new(1, 1000).with_hook(|_| Err(FormatError::invalid_data("bad sector")));
    let load = |r: &mut FakeReader| {
        SamplerSound::new("x", r, NoteSet::all(), 60, 0.0, 0.0, 1e30).unwrap_err()
    };
    let e = load(&mut broken);
    assert!(matches!(e, FormatsError::Format(_)));
    assert_eq!(e.code().as_str(), "SYRP-FORMAT-0002");
    let e = load(&mut FakeReader::new(2, u64::MAX / 2));
    assert_eq!(e.code().as_str(), "SYRP-FORMAT-0506");
    let catalogue = include_str!("../../../../errors/format.toml");
    assert!(catalogue.contains("code = \"SYRP-FORMAT-0506\""));
}

#[test]
fn b5_the_root_note_plays_the_sound_unchanged_and_ends_with_it() {
    let sampler = Sampler::new(vec![sound(2, 300, NoteSet::all(), 0.0, 0.0)]);
    let out = render::<f32>(&sampler, 2, 400, 64, &[VoiceEvent::note_on(10, 1, 60, 1.0)]);
    for ch in 0..2 {
        for (i, x) in out.channel(ch).iter().enumerate() {
            let want = if (10..310).contains(&i) {
                sample(ch, i as u64 - 10)
            } else {
                0.0
            };
            assert_eq!(*x, want, "channel {ch} frame {i}");
        }
    }
    let mut voice = SamplerVoice::<f32>::new(sampler);
    voice.prepare(48_000.0, 300, 2);
    voice.start(0, &NoteStart::new(1, 60, 1.0));
    let (mut l, mut r) = ([0.0; 300], [0.0; 300]);
    voice.render(&mut [&mut l, &mut r], 299);
    assert!(voice.active());
    voice.render(&mut [&mut l, &mut r], 1);
    assert!(!voice.active());
}

#[test]
fn b5_pitch_follows_the_note_the_rates_and_the_velocity() {
    let sampler = Sampler::new(vec![sound(1, 2000, NoteSet::all(), 0.0, 0.0)]);
    for note in [48, 59, 60, 61, 67, 72, 127, 0] {
        let out = render::<f32>(
            &sampler,
            1,
            500,
            500,
            &[VoiceEvent::note_on(0, 1, note, 0.5)],
        );
        for (i, &x) in out.channel(0).iter().enumerate() {
            assert!(
                close(x, reference(0, 2000, note, i) * 0.5),
                "note {note} frame {i}"
            );
        }
    }
    // A 48 kHz sound on a 96 kHz output moves half a frame at a time.
    let mut pool = sampler.pool::<f32>(1).unwrap();
    pool.prepare(96_000.0, 64, 1).unwrap();
    let mut out = AudioBuffer::new(1, 64).unwrap();
    pool.render(out.as_block_mut(), &[VoiceEvent::note_on(0, 1, 60, 1.0)]);
    assert_eq!(out.channel(0)[2], sample(0, 1));
    assert!(close(out.channel(0)[3], reference(0, 2000, 48, 3)));
}

#[test]
fn b5_mono_goes_to_both_outputs_and_stereo_to_left_and_right() {
    let on = [VoiceEvent::note_on(0, 1, 60, 1.0)];
    let mono = Sampler::new(vec![sound(1, 100, NoteSet::all(), 0.0, 0.0)]);
    let out = render::<f32>(&mono, 3, 100, 100, &on);
    assert_eq!(out.channel(0), out.channel(1));
    assert_eq!(out.channel(0)[7], sample(0, 7));
    assert_eq!(out.channel(2), [0.0; 100]);
    let stereo = Sampler::new(vec![sound(2, 100, NoteSet::all(), 0.0, 0.0)]);
    let out = render::<f32>(&stereo, 2, 100, 100, &on);
    assert_eq!(
        (out.channel(0)[7], out.channel(1)[7]),
        (sample(0, 7), sample(1, 7))
    );
}

#[test]
fn b5_one_output_gets_the_mean_of_a_stereo_sound_syrp_choice() {
    let stereo = Sampler::new(vec![sound(2, 100, NoteSet::all(), 0.0, 0.0)]);
    let on = [VoiceEvent::note_on(0, 1, 60, 1.0)];
    let out = render::<f32>(&stereo, 1, 100, 100, &on);
    assert_eq!(out.channel(0)[7], (sample(0, 7) + sample(1, 7)) * 0.5);
}

#[test]
fn b5_the_envelope_fades_in_and_out_and_ends_the_voice() {
    // 100 frames of attack and 200 of release at 48 kHz.
    let (attack, release) = (100.0 / 48_000.0, 200.0 / 48_000.0);
    let sampler = Sampler::new(vec![sound(1, 5000, NoteSet::all(), attack, release)]);
    let events = [
        VoiceEvent::note_on(0, 1, 60, 1.0),
        VoiceEvent::new(
            1000,
            VoiceEventKind::NoteOff {
                channel: 1,
                note: 60,
                velocity: 0.0,
            },
        ),
    ];
    let out = render::<f32>(&sampler, 1, 1500, 128, &events);
    for (i, &x) in out.channel(0).iter().enumerate() {
        let level = match i {
            0..100 => (i + 1) as f32 / 100.0,
            100..1000 => 1.0,
            1000..1200 => 1.0 - (i - 999) as f32 / 200.0,
            _ => 0.0,
        };
        assert!((x - sample(0, i as u64) * level).abs() < 1e-5, "frame {i}");
    }
    let mut voice = SamplerVoice::<f32>::new(sampler);
    voice.prepare(48_000.0, 200, 1);
    voice.start(0, &NoteStart::new(1, 60, 1.0));
    let mut out = [0.0; 200];
    voice.render(&mut [&mut out], 200);
    voice.stop(0, 0.0, true);
    voice.render(&mut [&mut out], 199);
    assert!(voice.active());
    voice.render(&mut [&mut out], 1);
    assert!(!voice.active());
    // Without a tail the voice is silent at once, and a new note fades in from nothing.
    voice.start(0, &NoteStart::new(1, 60, 1.0));
    voice.render(&mut [&mut out], 150);
    voice.stop(0, 0.0, false);
    assert!(!voice.active());
    voice.start(0, &NoteStart::new(1, 60, 1.0));
    voice.render(&mut [&mut out], 1);
    assert!(close(out[0], sample(0, 0) * 0.01));
}

#[test]
fn b5_set_envelope_replaces_the_fades() {
    let mut s = sound(1, 1000, NoteSet::all(), 1.0, 1.0);
    s.set_envelope(AdsrParams::new(0.0, 0.0, 0.25, 0.0));
    let on = [VoiceEvent::note_on(0, 1, 60, 1.0)];
    let out = render::<f32>(&Sampler::new(vec![s]), 1, 10, 10, &on);
    assert!(close(out.channel(0)[5], sample(0, 5) * 0.25));
}

#[test]
fn b5_the_first_sound_with_the_note_plays_syrp_choice() {
    let named = |name: &str, notes| {
        SamplerSound::new(name, &mut FakeReader::new(1, 10), notes, 60, 0.0, 0.0, 1.0).unwrap()
    };
    let sampler = Sampler::new(vec![
        named("low", NoteSet::range(0..=60)),
        named("high", NoteSet::range(60..=100)),
    ]);
    let name = |note| sampler.sound_for_note(note).map(SamplerSound::name);
    assert_eq!(
        [name(59), name(60), name(61)],
        [Some("low"), Some("low"), Some("high")]
    );
    assert_eq!((name(101), name(200)), (None, None));
    assert_eq!(sampler.sounds().len(), 2);
    // A note without a sound is silent and frees its voice.
    let mut pool = sampler.pool::<F32x4>(4).unwrap();
    pool.prepare(48_000.0, 16, 1).unwrap();
    let mut out = AudioBuffer::new(1, 16).unwrap();
    pool.render(out.as_block_mut(), &[VoiceEvent::note_on(0, 1, 101, 1.0)]);
    assert_eq!(out.channel(0), [0.0; 16]);
    assert_eq!(pool.active_voices(), 0);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn b5_b6_packs_and_block_sizes_agree_with_the_scalar_voice(
        notes in prop::collection::vec((0_u32..800, 40_u8..80, 0.1_f32..1.0, 1_u32..600), 1..8),
        block in 1_usize..300,
        channels in 1_u32..=2,
    ) {
        let split = NoteSet::range(0..=59);
        let sampler = Sampler::new(vec![
            sound(channels, 700, split, 0.001, 0.003),
            sound(1, 500, NoteSet::all(), 0.0, 0.002),
        ]);
        // One note at a time, so that the order of adding voices up cannot matter.
        for (c, (at, note, velocity, held)) in notes.into_iter().enumerate() {
            let channel = c as u8 + 1;
            let off = VoiceEventKind::NoteOff { channel, note, velocity: 0.0 };
            let events = [
                VoiceEvent::note_on(at, channel, note, velocity),
                VoiceEvent::new(at + held, off),
            ];
            let want = render::<f32>(&sampler, 2, 1500, 1500, &events);
            let all = [
                render::<f32>(&sampler, 2, 1500, block, &events),
                render::<F32x4>(&sampler, 2, 1500, block, &events),
                render::<F32x8>(&sampler, 2, 1500, block, &events),
            ];
            for got in &all {
                for ch in 0..2 {
                    for (a, b) in got.channel(ch).iter().zip(want.channel(ch)) {
                        prop_assert!(close(*a, *b), "{} {}", a, b);
                    }
                }
            }
        }
    }

    #[test]
    fn b5_b6_chords_agree_across_packs(
        notes in prop::collection::btree_set(40_u8..80, 2..8),
        block in 1_usize..300,
    ) {
        let sampler = Sampler::new(vec![sound(2, 700, NoteSet::all(), 0.001, 0.003)]);
        let events: Vec<_> = notes.iter().map(|&n| VoiceEvent::note_on(0, 1, n, 0.9)).collect();
        let want = render::<f32>(&sampler, 2, 900, 900, &events);
        let (four, eight) = (
            render::<F32x4>(&sampler, 2, 900, block, &events),
            render::<F32x8>(&sampler, 2, 900, block, &events),
        );
        for ch in 0..2 {
            for i in 0..900 {
                // Voices add up in another order, so the error scales with the voices, not
                // with a sum that may cancel out.
                let limit = 4.0 * f32::EPSILON * notes.len() as f32;
                prop_assert!((four.channel(ch)[i] - want.channel(ch)[i]).abs() <= limit);
                prop_assert!((eight.channel(ch)[i] - want.channel(ch)[i]).abs() <= limit);
            }
        }
    }
}
