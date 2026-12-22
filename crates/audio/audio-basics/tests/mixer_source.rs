// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.1-04 B3: the mixer, its control handle and what each thread does.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::thread::{self, ThreadId};

use proptest::prelude::*;
use syrp_audio_basics::AudioBuffer;
use syrp_audio_basics::sources::*;
use syrp_rt::{GuardedAllocator, no_alloc};

#[global_allocator]
static ALLOC: GuardedAllocator = GuardedAllocator;

const RATE: f64 = 48_000.0;

/// What happened to a [`Probe`].
#[derive(Default)]
struct Log {
    prepared: Mutex<Vec<(usize, f64)>>,
    pulls: AtomicUsize,
    releases: AtomicUsize,
    dropped_on: Mutex<Option<ThreadId>>,
}

/// Plays a constant and logs every call. It fails the test when it is played unprepared.
struct Probe {
    level: f32,
    ready: bool,
    log: Arc<Log>,
}

fn probe(level: f32) -> (Box<Probe>, Arc<Log>) {
    let log = Arc::new(Log::default());
    let source = Probe {
        level,
        ready: false,
        log: Arc::clone(&log),
    };
    (Box::new(source), log)
}

impl AudioSource for Probe {
    fn prepare_to_play(&mut self, samples: usize, rate: f64) {
        self.ready = true;
        self.log.prepared.lock().unwrap().push((samples, rate));
    }
    fn release_resources(&mut self) {
        self.ready = false;
        self.log.releases.fetch_add(1, SeqCst);
    }
    fn get_next_audio_block(&mut self, info: &mut AudioSourceChannelInfo<'_>) {
        assert!(self.ready, "played before it was prepared");
        for ch in 0..info.channels() {
            // An input is always handed silence.
            assert!(info.channel(ch).iter().all(|&s| s == 0.0));
            info.channel_mut(ch).fill(self.level);
        }
        self.log.pulls.fetch_add(1, SeqCst);
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        *self.log.dropped_on.lock().unwrap() = Some(thread::current().id());
    }
}

fn pull(mixer: &mut MixerAudioSource, channels: usize, sizes: &[usize]) -> AudioBuffer<f32> {
    let mut out = AudioBuffer::new(channels, sizes.iter().sum()).unwrap();
    out.as_block_mut().fill(9.0);
    no_alloc(|| {
        let mut start = 0;
        for &n in sizes {
            mixer.get_next_audio_block(&mut AudioSourceChannelInfo::new(
                out.as_block_mut(),
                start,
                n,
            ));
            start += n;
        }
    });
    out
}

fn clip(seed: usize) -> MemoryAudioSource {
    let mut b = AudioBuffer::new(2, 97 + seed).unwrap();
    for c in 0..2 {
        for (i, s) in b.channel_mut(c).iter_mut().enumerate() {
            *s = ((i * 7 + c * 31 + seed * 13) % 101) as f32 / 128.0 - 0.4;
        }
    }
    MemoryAudioSource::new(b, true)
}

#[test]
fn b3_output_is_the_sum_of_the_inputs() {
    let (inputs, mut mixer) = MixerAudioSource::new();
    mixer.prepare_to_play(64, RATE);
    assert_eq!(pull(&mut mixer, 2, &[64]).channel(1), &[0.0; 64]);
    let ids: Vec<_> = (0..3)
        .map(|i| inputs.add_input_source(Box::new(clip(i))))
        .collect();
    let mut want = AudioBuffer::<f32>::new(2, 500).unwrap();
    for i in 0..3 {
        let mut one = AudioBuffer::new(2, 500).unwrap();
        clip(i).get_next_audio_block(&mut AudioSourceChannelInfo::whole(one.as_block_mut()));
        for c in 0..2 {
            for (w, x) in want.channel_mut(c).iter_mut().zip(one.channel(c)) {
                *w += x;
            }
        }
    }
    let out = pull(&mut mixer, 2, &[500]); // longer than the prepared block
    assert_eq!(
        (out.channel(0), out.channel(1)),
        (want.channel(0), want.channel(1))
    );
    assert!(inputs.remove_input_source(ids[1]));
    assert_eq!(inputs.len(), 2);
    assert_ne!(pull(&mut mixer, 2, &[64]).channel(0), &[0.0; 64]);
    inputs.remove_all_inputs();
    assert!(inputs.is_empty());
    assert_eq!(pull(&mut mixer, 2, &[64]).channel(0), &[0.0; 64]);
}

#[test]
fn b3_only_the_active_region_is_filled_for_any_channel_count() {
    for channels in [0, 1, 7, 9, 64, MAX_CHANNELS, MAX_CHANNELS + 3] {
        for expected in [1, 512, 1_000_000] {
            let (inputs, mut mixer) = MixerAudioSource::new();
            let logs: Vec<_> = [0.25, 0.5]
                .map(|level| {
                    let (source, log) = probe(level);
                    inputs.add_input_source(source);
                    log
                })
                .into();
            mixer.prepare_to_play(expected, RATE);
            let mut out = AudioBuffer::new(channels, 700).unwrap();
            out.as_block_mut().fill(9.0);
            no_alloc(|| {
                mixer.get_next_audio_block(&mut AudioSourceChannelInfo::new(
                    out.as_block_mut(),
                    50,
                    600,
                ));
            });
            for c in 0..channels {
                let want = if c < MAX_CHANNELS { 0.75 } else { 0.0 };
                assert_eq!(out.channel(c)[50..650], [want; 600]);
                assert_eq!(out.channel(c)[..50], [9.0; 50]);
                assert_eq!(out.channel(c)[650..], [9.0; 50]);
            }
            assert!(logs.iter().all(|log| log.pulls.load(SeqCst) > 0));
        }
    }
}

#[test]
fn b3_inputs_are_prepared_before_they_play_and_released_with_the_mixer() {
    let (inputs, mut mixer) = MixerAudioSource::new();
    let (early, early_log) = probe(0.5);
    inputs.add_input_source(early);
    assert!(early_log.prepared.lock().unwrap().is_empty());
    assert_eq!(pull(&mut mixer, 1, &[8]).channel(0), &[0.0; 8]); // unprepared: silent
    mixer.prepare_to_play(128, 44_100.0);
    let (late, late_log) = probe(0.25);
    inputs.add_input_source(late);
    assert_eq!(*late_log.prepared.lock().unwrap(), [(128, 44_100.0)]);
    assert_eq!(pull(&mut mixer, 1, &[8]).channel(0), &[0.75; 8]);
    mixer.release_resources();
    assert_eq!(early_log.releases.load(SeqCst), 1);
    assert_eq!(late_log.releases.load(SeqCst), 1);
    assert_eq!(pull(&mut mixer, 1, &[8]).channel(0), &[0.0; 8]);
    let (idle, idle_log) = probe(0.125);
    inputs.add_input_source(idle);
    assert!(idle_log.prepared.lock().unwrap().is_empty());
    mixer.prepare_to_play(256, RATE);
    assert_eq!(
        *early_log.prepared.lock().unwrap(),
        [(128, 44_100.0), (256, RATE)]
    );
    assert_eq!(*idle_log.prepared.lock().unwrap(), [(256, RATE)]);
    assert_eq!(pull(&mut mixer, 1, &[8]).channel(0), &[0.875; 8]);
}

#[test]
fn b3_removed_sources_are_dropped_off_the_audio_thread() {
    let (inputs, mut mixer) = MixerAudioSource::new();
    mixer.prepare_to_play(32, RATE);
    let (source, log) = probe(0.5);
    let id = inputs.add_input_source(source);
    let dropped = || *log.dropped_on.lock().unwrap();
    // Take turns with an audio thread that is not allowed to touch the allocator.
    let turn = |mut mixer: MixerAudioSource| {
        thread::spawn(move || {
            let peak = pull(&mut mixer, 1, &[32]).channel(0)[0];
            (mixer, peak)
        })
        .join()
        .unwrap()
    };
    let (mixer, peak) = turn(mixer);
    assert_eq!(peak, 0.5);
    assert!(inputs.remove_input_source(id));
    assert!(!inputs.remove_input_source(id));
    inputs.collect();
    assert_eq!(dropped(), None); // the audio thread may still be playing it
    let (mixer, peak) = turn(mixer);
    assert_eq!(peak, 0.0);
    assert_eq!(dropped(), None); // retired, not dropped, by the audio thread
    inputs.collect();
    assert_eq!(dropped(), Some(thread::current().id()));
    assert_eq!(log.releases.load(SeqCst), 1);

    // Preparing also picks up removals; dropping the mixer and its handles frees the rest.
    let mut mixer = mixer;
    let (gone, gone_log) = probe(0.5);
    let (kept, kept_log) = probe(0.5);
    let id = inputs.add_input_source(gone);
    inputs.add_input_source(kept);
    pull(&mut mixer, 1, &[32]);
    inputs.remove_input_source(id);
    mixer.prepare_to_play(32, RATE);
    assert!(gone_log.dropped_on.lock().unwrap().is_some());
    assert_eq!(gone_log.prepared.lock().unwrap().len(), 1);
    drop(inputs);
    assert_eq!(pull(&mut mixer, 1, &[32]).channel(0)[0], 0.5); // plays on without a handle
    assert!(kept_log.dropped_on.lock().unwrap().is_none());
    drop(mixer);
    assert!(kept_log.dropped_on.lock().unwrap().is_some());
}

#[test]
fn b3_inputs_change_safely_while_another_thread_plays() {
    let rounds = if cfg!(miri) { 20 } else { 2_000 };
    let (inputs, mut mixer) = MixerAudioSource::new();
    mixer.prepare_to_play(16, RATE);
    let stop = Arc::new(AtomicBool::new(false));
    let blocks = Arc::new(AtomicUsize::new(0));
    let audio = thread::spawn({
        let (stop, blocks) = (Arc::clone(&stop), Arc::clone(&blocks));
        move || {
            let mut out = AudioBuffer::new(1, 16).unwrap();
            no_alloc(|| {
                while !stop.load(SeqCst) {
                    let mut info = AudioSourceChannelInfo::whole(out.as_block_mut());
                    mixer.get_next_audio_block(&mut info);
                    blocks.fetch_add(1, SeqCst);
                    // Every input plays 1/8, and there are at most four of them.
                    let y = out.channel(0)[0] * 8.0;
                    assert!(y.fract() == 0.0 && y <= 4.0);
                    assert!(out.channel(0).iter().all(|&s| s * 8.0 == y));
                }
            });
            (thread::current().id(), mixer)
        }
    });
    let mut logs = Vec::new();
    let mut ids = std::collections::VecDeque::new();
    for i in 0..rounds {
        let (source, log) = probe(0.125);
        ids.push_back(inputs.add_input_source(source));
        logs.push(log);
        if i % 5 == 0 {
            // Let the audio thread play some of the lists, not only the last one.
            let before = blocks.load(SeqCst);
            while blocks.load(SeqCst) == before && !audio.is_finished() {
                thread::yield_now();
            }
        }
        if ids.len() == 4 {
            if i % 50 == 0 {
                inputs.remove_all_inputs();
                ids.clear();
            } else {
                assert!(inputs.remove_input_source(ids.pop_front().unwrap()));
            }
        }
    }
    stop.store(true, SeqCst);
    let (audio_thread, mixer) = audio.join().unwrap();
    drop((mixer, inputs));
    assert!(logs.iter().filter(|log| log.pulls.load(SeqCst) > 0).count() >= rounds / 10);
    for log in logs {
        let on = log
            .dropped_on
            .lock()
            .unwrap()
            .expect("every source is dropped");
        assert_ne!(on, audio_thread);
        assert_eq!(log.prepared.lock().unwrap().len(), 1);
    }
}

#[test]
fn b3_mixers_nest() {
    let (inner_inputs, inner) = MixerAudioSource::new();
    let (outer_inputs, mut outer) = MixerAudioSource::new();
    outer.prepare_to_play(8, RATE);
    let (a, _) = probe(0.5);
    let (b, _) = probe(0.25);
    outer_inputs.add_input_source(a);
    outer_inputs.add_input_source(Box::new(inner));
    inner_inputs.clone().add_input_source(b);
    assert_eq!(pull(&mut outer, 2, &[8]).channel(1), &[0.75; 8]);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn b3_output_does_not_depend_on_block_sizes(
        sizes in prop::collection::vec(0_usize..900, 1..10),
        expected in 0_usize..600,
        channels in 1_usize..20,
    ) {
        let play = |sizes: &[usize]| {
            let (inputs, mut mixer) = MixerAudioSource::new();
            for i in 0..4 {
                inputs.add_input_source(Box::new(clip(i)));
            }
            mixer.prepare_to_play(expected, RATE);
            pull(&mut mixer, channels, sizes)
        };
        let (whole, parts) = (play(&[sizes.iter().sum()]), play(&sizes));
        for c in 0..channels {
            prop_assert_eq!(whole.channel(c), parts.channel(c));
        }
    }
}
