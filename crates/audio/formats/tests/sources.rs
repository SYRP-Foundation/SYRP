//! B3: the reader source and the buffered source.

mod common;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use common::{FakeReader, sample};
use proptest::prelude::*;
use syrp_audio_basics::AudioBuffer;
use syrp_audio_basics::sources::{
    AudioSource, AudioSourceChannelInfo, MemoryAudioSource, PositionableAudioSource,
};
use syrp_error::Diagnostic;
use syrp_format_api::FormatError;
use syrp_formats::{BufferingAudioSource, ReaderSource};
use syrp_rt::{GuardedAllocator, no_alloc};
use syrp_thread::{Priority, TimeSliceThread};

#[global_allocator]
static ALLOCATOR: GuardedAllocator = GuardedAllocator;

/// Longer than any test should take; reaching it fails the test.
const LONG: Duration = Duration::from_secs(60);

fn disk() -> TimeSliceThread {
    let thread = TimeSliceThread::new("disk");
    thread.start(Priority::Normal).unwrap();
    thread
}

fn file(channels: u32, length: u64) -> ReaderSource {
    ReaderSource::new(Box::new(FakeReader::new(channels, length)))
}

fn next(source: &mut dyn AudioSource, channels: usize, frames: usize) -> AudioBuffer<f32> {
    let mut out = AudioBuffer::new(channels, frames).unwrap();
    out.as_block_mut().fill(f32::NAN);
    source.get_next_audio_block(&mut AudioSourceChannelInfo::whole(out.as_block_mut()));
    out
}

/// Waits for the next block, then renders it under the allocation guard.
fn next_ready(
    source: &mut BufferingAudioSource,
    channels: usize,
    frames: usize,
) -> AudioBuffer<f32> {
    let mut out = AudioBuffer::new(channels, frames).unwrap();
    out.as_block_mut().fill(f32::NAN);
    let mut info = AudioSourceChannelInfo::whole(out.as_block_mut());
    assert!(source.wait_for_next_audio_block_ready(&info, LONG));
    no_alloc(|| source.get_next_audio_block(&mut info));
    out
}

fn same(a: &AudioBuffer<f32>, b: &AudioBuffer<f32>) -> bool {
    (0..a.channels()).all(|ch| a.channel(ch) == b.channel(ch))
}

#[test]
fn b3_reader_source_plays_to_the_end_then_is_silent() {
    let mut s = file(2, 100);
    s.prepare_to_play(64, 48_000.0);
    assert_eq!((s.total_length(), s.is_looping()), (100, false));
    s.set_next_read_position(-10);
    let out = next(&mut s, 2, 60);
    for ch in 0..2 {
        assert_eq!(out.channel(ch)[..10], [0.0; 10]);
        assert_eq!(out.channel(ch)[10], sample(ch, 0));
    }
    assert_eq!(s.next_read_position(), 50);
    let out = next(&mut s, 2, 60);
    assert_eq!(out.channel(1)[49], sample(1, 99));
    assert_eq!(out.channel(1)[50..], [0.0; 10]);
    assert_eq!(s.next_read_position(), 100);
    assert_eq!(next(&mut s, 2, 9).channel(0), [0.0; 9]);
    s.release_resources();
}

#[test]
fn b3_reader_source_loops_across_the_seam() {
    let mut s = file(1, 7);
    s.set_looping(true);
    s.set_next_read_position(5);
    let out = next(&mut s, 1, 20);
    for (i, x) in out.channel(0).iter().enumerate() {
        assert_eq!(*x, sample(0, (5 + i as u64) % 7));
    }
    assert_eq!(s.next_read_position(), 25);
    s.set_looping(false);
    assert_eq!(s.next_read_position(), 4);
    // An empty file has nothing to loop.
    let mut empty = file(1, 0);
    empty.set_looping(true);
    assert_eq!(next(&mut empty, 1, 4).channel(0), [0.0; 4]);
}

#[test]
fn b3_reader_source_copies_the_last_channel_into_extra_ones_syrp_choice() {
    let out = next(&mut file(1, 100), 2, 50);
    assert_eq!(out.channel(0), out.channel(1));
    let out = next(&mut file(2, 100), 4, 50);
    assert_eq!(out.channel(3), out.channel(1));
    assert_ne!(out.channel(0), out.channel(1));
    // Fewer channels than the file has is fine too.
    assert_eq!(next(&mut file(2, 100), 1, 50).channel(0), out.channel(0));
}

#[test]
fn b3_reader_source_is_silent_on_an_error_and_keeps_the_first() {
    let mut calls = 0;
    let reader = FakeReader::new(1, 100).with_hook(move |_| {
        calls += 1;
        match calls {
            1 | 2 => Err(FormatError::invalid_data(format!("failure {calls}"))),
            _ => Ok(()),
        }
    });
    let mut s = ReaderSource::new(Box::new(reader));
    assert_eq!(next(&mut s, 1, 10).channel(0), [0.0; 10]);
    next(&mut s, 1, 10);
    assert_eq!(next(&mut s, 1, 10).channel(0)[0], sample(0, 20));
    assert!(s.take_error().unwrap().to_string().contains("failure 1"));
    assert!(s.take_error().is_none());
}

#[derive(Debug, Clone)]
enum Step {
    Seek(i64),
    Loop(bool),
    Play(usize),
}

fn steps() -> impl Strategy<Value = Vec<Step>> {
    let step = prop_oneof![
        (-600_i64..6000).prop_map(Step::Seek),
        any::<bool>().prop_map(Step::Loop),
        (0_usize..1000).prop_map(Step::Play),
        (0_usize..1000).prop_map(Step::Play),
    ];
    prop::collection::vec(step, 1..20)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn b3_b6_buffered_playback_equals_direct_playback(steps in steps(), length in 0_u64..5000) {
        let thread = disk();
        let mut direct = file(2, length);
        let mut s = BufferingAudioSource::new(file(2, length), &thread, 1000, 2, true).unwrap();
        s.prepare_to_play(256, 48_000.0);
        for step in steps {
            match step {
                Step::Seek(p) => {
                    direct.set_next_read_position(p);
                    no_alloc(|| s.set_next_read_position(p));
                }
                Step::Loop(on) => {
                    direct.set_looping(on);
                    no_alloc(|| s.set_looping(on));
                }
                Step::Play(n) => {
                    prop_assert!(same(&next_ready(&mut s, 2, n), &next(&mut direct, 2, n)));
                }
            }
            prop_assert_eq!(s.next_read_position(), direct.next_read_position());
            prop_assert_eq!(s.is_looping(), direct.is_looping());
        }
    }
}

#[test]
fn b3_b6_frames_not_loaded_are_silent_never_stale() {
    // A slow source, played and seeked without ever waiting: every frame is right or silent.
    let reader = FakeReader::new(2, 1 << 20).with_hook(|_| {
        std::thread::sleep(Duration::from_micros(300));
        Ok(())
    });
    let thread = disk();
    let source = ReaderSource::new(Box::new(reader));
    let mut s = BufferingAudioSource::new(source, &thread, 2048, 2, true).unwrap();
    s.prepare_to_play(128, 48_000.0);
    let mut out = AudioBuffer::<f32>::new(2, 128).unwrap();
    let (mut loaded, mut silent, mut seed) = (0_u64, 0_u64, 1_u64);
    let end = Instant::now() + Duration::from_millis(1500);
    let mut round = 0;
    while Instant::now() < end {
        round += 1;
        if round % 40 == 0 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            // Often a multiple of the ring away, where blocks share slots.
            s.set_next_read_position(((seed >> 40) % 64 * 2304) as i64);
        }
        let at = s.next_read_position() as u64;
        let mut info = AudioSourceChannelInfo::whole(out.as_block_mut());
        no_alloc(|| s.get_next_audio_block(&mut info));
        for i in 0..128 {
            for ch in 0..2 {
                let (x, want) = (out.channel(ch)[i], sample(ch, at + i as u64));
                assert!(
                    x == want || x == 0.0,
                    "frame {} channel {ch}: {x}",
                    at + i as u64
                );
                *(if x == want { &mut loaded } else { &mut silent }) += 1;
            }
        }
        std::thread::sleep(Duration::from_micros(100));
    }
    assert!(loaded > 0 && silent > 0, "{loaded} loaded, {silent} silent");
}

#[test]
fn b3_prepare_with_prefill_waits_for_the_first_block() {
    let reader = FakeReader::new(1, 10_000).with_hook(|_| {
        std::thread::sleep(Duration::from_millis(20));
        Ok(())
    });
    let thread = disk();
    let source = ReaderSource::new(Box::new(reader));
    let mut s = BufferingAudioSource::new(source, &thread, 4096, 1, true).unwrap();
    s.set_next_read_position(3000);
    s.prepare_to_play(512, 48_000.0);
    assert_eq!(next(&mut s, 1, 512).channel(0)[511], sample(0, 3511));
}

/// Records the calls it gets and the thread they come on.
struct Recorder {
    calls: Arc<Mutex<Vec<(&'static str, std::thread::ThreadId)>>>,
    inner: MemoryAudioSource,
    rate: Arc<AtomicU64>,
}

impl Recorder {
    fn note(&self, call: &'static str) {
        let id = std::thread::current().id();
        self.calls.lock().unwrap().push((call, id));
    }
}

impl AudioSource for Recorder {
    fn prepare_to_play(&mut self, _: usize, rate: f64) {
        self.note("prepare");
        self.rate.store(rate as u64, Ordering::Relaxed);
    }
    fn release_resources(&mut self) {
        self.note("release");
    }
    fn get_next_audio_block(&mut self, info: &mut AudioSourceChannelInfo<'_>) {
        self.note("block");
        self.inner.get_next_audio_block(info);
        // The rate shows in the output, so audio from before a prepare can be told apart.
        let rate = self.rate.load(Ordering::Relaxed) as f32;
        info.active_region().fill(rate);
    }
}

impl PositionableAudioSource for Recorder {
    fn set_next_read_position(&mut self, position: i64) {
        self.note("seek");
        self.inner.set_next_read_position(position);
    }
    fn next_read_position(&self) -> i64 {
        self.inner.next_read_position()
    }
    fn total_length(&self) -> i64 {
        self.inner.total_length()
    }
    fn is_looping(&self) -> bool {
        false // cannot loop, and ignores `set_looping`
    }
}

#[test]
fn b3_the_source_runs_only_on_the_background_thread_and_is_prepared_and_released() {
    let calls = Arc::<Mutex<Vec<_>>>::default();
    let source = Recorder {
        calls: Arc::clone(&calls),
        inner: MemoryAudioSource::new(AudioBuffer::new(1, 5000).unwrap(), false),
        rate: Arc::default(),
    };
    let thread = disk();
    let mut s = BufferingAudioSource::new(source, &thread, 1000, 1, true).unwrap();
    assert_eq!(next(&mut s, 1, 4).channel(0), [0.0; 4], "not prepared");
    assert_eq!(s.next_read_position(), 0);
    let info_ready = |s: &BufferingAudioSource| {
        let mut b = AudioBuffer::new(1, 10).unwrap();
        s.wait_for_next_audio_block_ready(&AudioSourceChannelInfo::whole(b.as_block_mut()), LONG)
    };
    assert!(!info_ready(&s));
    for rate in [100.0, 200.0] {
        s.prepare_to_play(100, rate);
        assert_eq!(next(&mut s, 1, 1).channel(0), [rate as f32]);
    }
    s.release_resources();
    assert_eq!(next(&mut s, 1, 1).channel(0), [0.0]);
    assert!(!info_ready(&s));
    let end = Instant::now() + LONG;
    while calls.lock().unwrap().last().unwrap().0 != "release" {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(1));
    }
    let me = std::thread::current().id();
    let calls = calls.lock().unwrap();
    assert!(calls.iter().all(|(_, id)| *id != me));
    let prepares = calls.iter().filter(|(c, _)| *c == "prepare").count();
    assert_eq!(prepares, 2);
}

#[test]
fn b3_a_source_that_cannot_loop_reports_so_and_stops_at_its_end() {
    let source = Recorder {
        calls: Arc::default(),
        inner: MemoryAudioSource::new(AudioBuffer::new(1, 300).unwrap(), false),
        rate: Arc::default(),
    };
    let thread = disk();
    let mut s = BufferingAudioSource::new(source, &thread, 1000, 1, true).unwrap();
    s.set_looping(true);
    s.prepare_to_play(100, 48_000.0);
    assert!(!s.is_looping());
    next_ready(&mut s, 1, 500);
    assert_eq!(s.next_read_position(), 300);
}

#[test]
fn b3_wait_gives_up_after_the_timeout_and_on_blocks_longer_than_the_buffer() {
    let (gate, wait) = mpsc::channel::<()>();
    let started = Arc::new(AtomicBool::new(false));
    let reader = FakeReader::new(1, 10_000).with_hook({
        let started = Arc::clone(&started);
        move |_| {
            started.store(true, Ordering::Relaxed);
            let _ = wait.recv();
            Ok(())
        }
    });
    let thread = disk();
    let source = ReaderSource::new(Box::new(reader));
    let mut s = BufferingAudioSource::new(source, &thread, 1000, 1, false).unwrap();
    s.prepare_to_play(100, 48_000.0); // does not wait
    let mut buffer = AudioBuffer::new(1, 5000).unwrap();
    let info = AudioSourceChannelInfo::new(buffer.as_block_mut(), 0, 100);
    let before = Instant::now();
    assert!(!s.wait_for_next_audio_block_ready(&info, Duration::from_millis(30)));
    assert!(before.elapsed() >= Duration::from_millis(30));
    let long = AudioSourceChannelInfo::whole(buffer.as_block_mut());
    assert!(!s.wait_for_next_audio_block_ready(&long, Duration::MAX));
    drop(gate);
    let info = AudioSourceChannelInfo::new(buffer.as_block_mut(), 0, 100);
    assert!(s.wait_for_next_audio_block_ready(&info, Duration::MAX));
    assert!(started.load(Ordering::Relaxed));
    // Without its thread the source plays silence, and waiting ends at once.
    drop(thread);
    s.set_next_read_position(9000);
    assert!(!s.wait_for_next_audio_block_ready(&info, Duration::MAX));
    assert_eq!(next(&mut s, 1, 9).channel(0), [0.0; 9]);
}

#[test]
fn b3_channels_past_the_buffered_ones_are_silent_and_far_positions_are_safe() {
    let thread = disk();
    let mut s = BufferingAudioSource::new(file(2, 5000), &thread, 1000, 1, true).unwrap();
    s.prepare_to_play(100, 48_000.0);
    let out = next_ready(&mut s, 3, 100);
    assert_eq!(out.channel(0)[99], sample(0, 99));
    assert_eq!(
        (out.channel(1), out.channel(2)),
        (&[0.0; 100][..], &[0.0; 100][..])
    );
    for p in [i64::MIN, i64::MAX] {
        s.set_next_read_position(p);
        assert_eq!(s.next_read_position(), p.signum() << 62);
        assert_eq!(next_ready(&mut s, 1, 100).channel(0), [0.0; 100]);
    }
}

#[test]
fn b3_a_buffer_that_cannot_be_allocated_is_an_error() {
    let thread = TimeSliceThread::new("not started");
    for (frames, channels) in [(usize::MAX, 2), (1000, usize::MAX), (usize::MAX / 64, 1)] {
        let e = BufferingAudioSource::new(file(1, 9), &thread, frames, channels, true);
        assert_eq!(e.unwrap_err().code().as_str(), "SYRP-FORMAT-0503");
    }
    assert_eq!(thread.num_clients(), 0);
}

#[test]
fn b3_a_load_begun_before_a_seek_does_not_evict_what_is_ready() {
    const BLOCK: u64 = 256; // the smallest block, and five of them for 1000 frames
    let (entered, in_flight) = mpsc::channel();
    let (gate, opened) = mpsc::channel::<()>();
    let (evicted, reloaded) = mpsc::channel();
    let mut loads_of_block_1 = 0;
    let reader = FakeReader::new(1, 10_000).with_hook(move |start| {
        if start == 6 * BLOCK {
            let _ = entered.send(());
            let _ = opened.recv();
        }
        loads_of_block_1 += u32::from(start == BLOCK);
        if loads_of_block_1 == 2 {
            let _ = evicted.send(());
            let _ = opened.recv();
        }
        Ok(())
    });
    let thread = disk();
    let source = ReaderSource::new(Box::new(reader));
    let mut s = BufferingAudioSource::new(source, &thread, 1000, 1, true).unwrap();
    s.prepare_to_play(256, 48_000.0);
    next_ready(&mut s, 1, 600);
    // Block 6 is now being loaded, into the slot that still holds block 1.
    in_flight.recv_timeout(LONG).unwrap();
    s.set_next_read_position(300);
    let mut out = AudioBuffer::<f32>::new(1, 200).unwrap();
    let mut info = AudioSourceChannelInfo::whole(out.as_block_mut());
    assert!(s.wait_for_next_audio_block_ready(&info, LONG));
    gate.send(()).unwrap();
    let again = reloaded.recv_timeout(Duration::from_millis(100));
    s.get_next_audio_block(&mut info);
    drop(gate);
    assert_eq!(again, Err(mpsc::RecvTimeoutError::Timeout));
    for (i, x) in out.channel(0).iter().enumerate() {
        assert_eq!(*x, sample(0, 300 + i as u64), "{i}");
    }
}

/// Reports each loop mode it is given, then holds the thread until told to go on.
struct SlowToLoop {
    inner: MemoryAudioSource,
    asked: mpsc::Sender<bool>,
    go_on: mpsc::Receiver<()>,
}

impl AudioSource for SlowToLoop {
    fn prepare_to_play(&mut self, samples_per_block_expected: usize, sample_rate: f64) {
        self.inner
            .prepare_to_play(samples_per_block_expected, sample_rate);
    }
    fn release_resources(&mut self) {
        self.inner.release_resources();
    }
    fn get_next_audio_block(&mut self, info: &mut AudioSourceChannelInfo<'_>) {
        self.inner.get_next_audio_block(info);
    }
}

impl PositionableAudioSource for SlowToLoop {
    fn set_next_read_position(&mut self, position: i64) {
        self.inner.set_next_read_position(position);
    }
    fn next_read_position(&self) -> i64 {
        self.inner.next_read_position()
    }
    fn total_length(&self) -> i64 {
        self.inner.total_length()
    }
    fn is_looping(&self) -> bool {
        self.inner.is_looping()
    }
    fn set_looping(&mut self, should_loop: bool) {
        let _ = self.asked.send(should_loop);
        let _ = self.go_on.recv();
        self.inner.set_looping(should_loop);
    }
}

#[test]
fn b3_a_loop_change_being_applied_does_not_undo_a_newer_one() {
    let (asked, applying) = mpsc::channel();
    let (gate, go_on) = mpsc::channel();
    let source = SlowToLoop {
        inner: MemoryAudioSource::new(AudioBuffer::new(1, 100).unwrap(), false),
        asked,
        go_on,
    };
    let thread = disk();
    let mut s = BufferingAudioSource::new(source, &thread, 1000, 1, false).unwrap();
    s.set_looping(true);
    assert_eq!(applying.recv_timeout(LONG), Ok(true));
    s.set_looping(false);
    gate.send(()).unwrap();
    // `true` has been applied, and `false` has not yet.
    assert_eq!(applying.recv_timeout(LONG), Ok(false));
    let looping = s.is_looping();
    drop(gate);
    assert!(!looping);
}
