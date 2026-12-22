//! B2: the subsection and buffering readers.

mod common;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use common::{FakeReader, expected, read};
use proptest::prelude::*;
use syrp_audio_api::{AudioBlockMut, ChannelSet};
use syrp_error::Diagnostic;
use syrp_format_api::{AudioReader, AudioSpec, FormatError, MetadataItem, SampleKind, Tag};
use syrp_formats::{BufferingReader, FormatsError, SubsectionReader};
use syrp_thread::{Priority, TimeSliceThread};

/// Longer than any test should take; reaching it fails the test.
const LONG: Duration = Duration::from_secs(60);

fn disk() -> TimeSliceThread {
    let thread = TimeSliceThread::new("disk");
    thread.start(Priority::Normal).unwrap();
    thread
}

/// Reads until no frame is missing.
fn read_when_loaded(r: &mut BufferingReader, channels: usize, start: i64, n: usize) -> Vec<f32> {
    let end = Instant::now() + LONG;
    loop {
        let before = r.timed_out_reads();
        let out = read(r, channels, start, n).unwrap();
        if r.timed_out_reads() == before {
            return out;
        }
        assert!(Instant::now() < end, "never loaded");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn b2_subsection_maps_frame_zero_and_is_silent_outside_the_window() {
    let mut r = SubsectionReader::new(Box::new(FakeReader::new(2, 1000)), 100, 100);
    assert_eq!(r.length(), 100);
    let got = read(&mut r, 2, -5, 110).unwrap();
    for ch in 0..2 {
        for i in 0..110 {
            let want = match i {
                5..105 => common::sample(ch, 95 + i as u64),
                _ => 0.0,
            };
            assert_eq!(got[ch * 110 + i], want, "{ch} {i}");
        }
    }
    assert_eq!(r.into_inner().length(), 1000);
}

#[test]
fn b2_subsection_window_is_cut_to_the_source() {
    for (start, length, want) in [
        (900, 200, 100),
        (0, u64::MAX, 1000),
        (1000, 1, 0),
        (u64::MAX, u64::MAX, 0),
        (10, 0, 0),
    ] {
        let mut r = SubsectionReader::new(Box::new(FakeReader::new(1, 1000)), start, length);
        assert_eq!(r.length(), want);
        assert_eq!(read(&mut r, 1, want as i64, 4).unwrap(), [0.0; 4]);
    }
}

#[test]
fn b2_wrappers_pass_the_spec_and_metadata_through_syrp_choice() {
    let source = || {
        let mut r = FakeReader::new(3, 1000);
        r.metadata
            .push(MetadataItem::Tag(Tag::Title, "Take 1".into()));
        Box::new(r)
    };
    let thread = TimeSliceThread::new("not started");
    let part = SubsectionReader::new(source(), 5, 5);
    let buffered = BufferingReader::new(source(), &thread, 100).unwrap();
    for r in [&part as &dyn AudioReader, &buffered] {
        assert_eq!(r.spec(), source().spec());
        assert_eq!(r.metadata().tag(&Tag::Title), Some("Take 1"));
    }
    assert_eq!(buffered.length(), 1000);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn b2_b6_subsection_reads_equal_slices_of_a_full_read(
        start in 0_u64..1200, length in 0_u64..1200, at in -50_i64..1300, n in 1_usize..400,
    ) {
        let full = expected(2, 0, 1000, 1000);
        let mut r = SubsectionReader::new(Box::new(FakeReader::new(2, 1000)), start, length);
        let got = read(&mut r, 2, at, n).unwrap();
        for ch in 0..2 {
            for i in 0..n {
                let p = at + i as i64;
                let inside = p >= 0 && (p as u64) < length && start + (p as u64) < 1000;
                let want = if inside { full[ch * 1000 + (start as i64 + p) as usize] } else { 0.0 };
                prop_assert_eq!(got[ch * n + i], want);
            }
        }
    }

    #[test]
    fn b2_b6_buffered_random_seeks_equal_direct_reads(
        seeks in prop::collection::vec((-300_i64..21_000, 1_usize..3000), 1..12),
        buffer in 0_usize..5000,
    ) {
        let thread = disk();
        let source = Box::new(FakeReader::new(2, 20_000));
        let mut r = BufferingReader::new(source, &thread, buffer).unwrap();
        // Waiting reads work even when they are longer than the whole buffer.
        r.set_read_timeout(LONG);
        for (start, n) in seeks {
            prop_assert_eq!(read(&mut r, 2, start, n).unwrap(), expected(2, start, n, 20_000));
        }
        prop_assert_eq!(r.timed_out_reads(), 0);
    }
}

#[test]
fn b2_b6_reads_without_a_timeout_find_the_frames_once_loaded() {
    let thread = disk();
    let mut r = BufferingReader::new(Box::new(FakeReader::new(1, 100_000)), &thread, 4000).unwrap();
    for start in [0, 4000, 90_123, 99_000, 17, 50_255] {
        assert_eq!(
            read_when_loaded(&mut r, 1, start, 4000),
            expected(1, start, 4000, 100_000)
        );
    }
}

#[test]
fn b2_a_read_that_times_out_is_silent_and_counted_syrp_choice() {
    let thread = TimeSliceThread::new("not started");
    let mut r = BufferingReader::new(Box::new(FakeReader::new(1, 10_000)), &thread, 1000).unwrap();
    assert_eq!(read(&mut r, 1, 0, 700).unwrap(), [0.0; 700]);
    assert_eq!(r.timed_out_reads(), 1);
    r.set_read_timeout(Duration::from_millis(30));
    let before = Instant::now();
    assert_eq!(read(&mut r, 1, 0, 5000).unwrap(), [0.0; 5000]);
    let took = before.elapsed();
    assert!(took >= Duration::from_millis(30), "{took:?}");
    assert_eq!(r.timed_out_reads(), 2);
    // Frames outside the file are not missing.
    assert_eq!(read(&mut r, 1, 10_000, 10).unwrap(), [0.0; 10]);
    assert_eq!(r.timed_out_reads(), 2);
}

#[test]
fn b2_only_the_missing_part_is_silent() {
    // The source blocks from its second block on, until the gate opens.
    let (gate, wait) = mpsc::channel::<()>();
    let source = FakeReader::new(1, 10_000).with_hook(move |start| {
        if start > 0 {
            let _ = wait.recv();
        }
        Ok(())
    });
    let thread = disk();
    let mut r = BufferingReader::new(Box::new(source), &thread, 1000).unwrap();
    let block = 256; // the smallest block, used for small buffers
    read_when_loaded(&mut r, 1, 0, block);
    let got = read(&mut r, 1, 0, 2 * block).unwrap();
    assert_eq!(got[..block], expected(1, 0, block, 10_000));
    assert_eq!(got[block..], vec![0.0; block]);
    drop(gate);
    assert_eq!(
        read_when_loaded(&mut r, 1, 0, 2 * block),
        expected(1, 0, 2 * block, 10_000)
    );
}

#[test]
fn b2_a_source_error_reaches_the_read_that_needs_it_and_is_retried() {
    let broken = Arc::new(AtomicBool::new(true));
    let source = FakeReader::new(1, 1000).with_hook({
        let broken = Arc::clone(&broken);
        move |_| match broken.load(Ordering::Relaxed) {
            true => Err(FormatError::invalid_data("bad sector")),
            false => Ok(()),
        }
    });
    let thread = disk();
    let mut r = BufferingReader::new(Box::new(source), &thread, 1000).unwrap();
    r.set_read_timeout(LONG);
    let e = read(&mut r, 1, 0, 1000).unwrap_err();
    assert!(e.to_string().contains("bad sector"));
    broken.store(false, Ordering::Relaxed);
    let end = Instant::now() + LONG;
    let got = loop {
        // Blocks that failed before the repair report it once each.
        match read(&mut r, 1, 0, 1000) {
            Ok(got) => break got,
            Err(_) => assert!(Instant::now() < end),
        }
    };
    assert_eq!(got, expected(1, 0, 1000, 1000));
}

#[test]
fn b2_deep_sources_are_buffered_without_loss() {
    for (bits, kind) in [(32, SampleKind::Int), (64, SampleKind::Float)] {
        let mut source = FakeReader::new(1, 1000);
        source.spec = AudioSpec::new(48_000.0, ChannelSet::mono(), bits, kind).unwrap();
        let thread = disk();
        let mut r = BufferingReader::new(Box::new(source), &thread, 1000).unwrap();
        r.set_read_timeout(LONG);
        let mut out = [0.0_f64; 1000];
        let block = AudioBlockMut::new(&mut out, 1, 1000, 1000).unwrap();
        r.read(block.into(), 0).unwrap();
        for (i, x) in out.iter().enumerate() {
            assert_eq!(*x, f64::from(common::sample(0, i as u64)) + 1e-12);
        }
        assert_eq!(read(&mut r, 1, 0, 9).unwrap(), expected(1, 0, 9, 1000));
    }
}

#[test]
fn b2_no_more_than_the_buffer_is_read_ahead() {
    let furthest = Arc::new(AtomicU64::new(0));
    let source = FakeReader::new(1, 1 << 40).with_hook({
        let furthest = Arc::clone(&furthest);
        move |start| {
            furthest.fetch_max(start, Ordering::Relaxed);
            Ok(())
        }
    });
    let thread = disk();
    let mut r = BufferingReader::new(Box::new(source), &thread, 4096).unwrap();
    read_when_loaded(&mut r, 1, 0, 4096);
    std::thread::sleep(Duration::from_millis(30));
    // The read ended at 4096, and one block more than asked for is kept.
    let furthest = furthest.load(Ordering::Relaxed);
    assert!((4096..=2 * 4096).contains(&furthest), "{furthest}");
}

#[test]
fn b2_a_buffer_that_cannot_be_allocated_is_an_error() {
    let thread = TimeSliceThread::new("not started");
    let source = Box::new(FakeReader::new(64, u64::MAX / 2));
    let e = BufferingReader::new(source, &thread, usize::MAX / 2).unwrap_err();
    assert!(matches!(e, FormatsError::BufferTooLarge { .. }));
    assert_eq!(e.code().as_str(), "SYRP-FORMAT-0503");
    assert_eq!(thread.num_clients(), 0);
}

#[test]
fn b2_dropping_the_reader_removes_the_client() {
    let thread = disk();
    let r = BufferingReader::new(Box::new(FakeReader::new(1, 1000)), &thread, 1000).unwrap();
    assert_eq!(thread.num_clients(), 1);
    drop(r);
    let end = Instant::now() + LONG;
    while thread.num_clients() > 0 {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn b2_a_read_never_hangs_once_the_thread_or_the_source_is_gone() {
    let thread = TimeSliceThread::new("not started");
    let mut r = BufferingReader::new(Box::new(FakeReader::new(1, 1000)), &thread, 1000).unwrap();
    r.set_read_timeout(Duration::MAX);
    drop(thread);
    assert_eq!(read(&mut r, 1, 0, 10).unwrap(), [0.0; 10]);

    let source = FakeReader::new(1, 1000).with_hook(|_| panic!("a broken decoder"));
    let thread = disk();
    let mut r = BufferingReader::new(Box::new(source), &thread, 1000).unwrap();
    r.set_read_timeout(Duration::MAX);
    assert_eq!(read(&mut r, 1, 0, 10).unwrap(), [0.0; 10]);
    assert_eq!(r.timed_out_reads(), 1);
}

#[test]
fn b2_reads_across_the_end_do_not_wait_for_frames_past_it() {
    let thread = disk();
    let mut r = BufferingReader::new(Box::new(FakeReader::new(1, 1000)), &thread, 1000).unwrap();
    r.set_read_timeout(Duration::MAX);
    assert_eq!(
        read(&mut r, 1, 900, 5000).unwrap(),
        expected(1, 900, 5000, 1000)
    );
    assert_eq!(read(&mut r, 1, 7000, 10).unwrap(), [0.0; 10]);
    assert_eq!(r.timed_out_reads(), 0);
}

#[test]
fn b2_calling_read_samples_across_the_end_does_not_hang_either() {
    // `read` never asks for frames past the end, but `read_samples` can be called directly.
    let (done, wait) = mpsc::channel();
    std::thread::spawn(move || {
        let thread = disk();
        let source = Box::new(FakeReader::new(1, 1000));
        let mut r = BufferingReader::new(source, &thread, 1000).unwrap();
        r.set_read_timeout(Duration::MAX);
        for start in [900, 7000] {
            let mut out = vec![f32::NAN; 5000];
            let block = AudioBlockMut::new(&mut out, 1, 5000, 5000).unwrap();
            r.read_samples(block.into(), start).unwrap();
            assert_eq!(out, expected(1, start as i64, 5000, 1000));
        }
        done.send(r.timed_out_reads()).unwrap();
    });
    assert_eq!(wait.recv_timeout(Duration::from_secs(20)), Ok(0));
}
