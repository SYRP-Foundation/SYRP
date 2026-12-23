// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B4: `MidiMessageCollector`.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;

use syrp_devices::{MidiCollectorReader, MidiMessageCollector};
use syrp_midi::{MidiBuffer, MidiData, MidiMessage};
use syrp_rt::AtomicF64;

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

const RATE: f64 = 1000.0; // one frame is a millisecond

fn note(number: u8) -> MidiMessage {
    MidiMessage::note_on(1, number, 100).unwrap()
}

/// A collector whose clock the test sets.
struct Rig {
    time: Arc<AtomicF64>,
    collector: MidiMessageCollector,
    reader: MidiCollectorReader,
}

impl Rig {
    fn new(capacity: usize) -> Self {
        let time = Arc::new(AtomicF64::new(0.0));
        let clock = Arc::clone(&time);
        let (collector, mut reader) =
            MidiMessageCollector::with_clock(capacity, move || clock.load(Ordering::SeqCst));
        reader.reset(RATE);
        Rig {
            time,
            collector,
            reader,
        }
    }

    /// A message with a timestamp arrives at `now`, in milliseconds.
    fn add(&self, now: f64, number: u8, timestamp: f64) {
        self.time.store(now / 1000.0, Ordering::SeqCst);
        let message = note(number).with_timestamp(timestamp / 1000.0);
        assert!(self.collector.add_message_to_queue(&message));
    }

    /// Takes a block at `now`, in milliseconds: note numbers and offsets.
    fn block(&mut self, now: f64, frames: u32) -> Vec<(u8, u32)> {
        self.time.store(now / 1000.0, Ordering::SeqCst);
        let mut block = MidiBuffer::with_capacity(64, 4096);
        syrp_rt::no_alloc(|| {
            self.reader
                .remove_next_block_of_messages(&mut block, frames);
        });
        let events = block.iter();
        events
            .map(|e| (e.note_number().unwrap(), e.sample_offset()))
            .collect()
    }
}

#[test]
fn b4_messages_keep_their_distance_across_blocks() {
    let mut rig = Rig::new(64);
    assert_eq!(rig.block(100.0, 100), []);
    for (note, time) in [(1, 100.0), (2, 130.0), (3, 199.0)] {
        rig.add(time, note, time);
    }
    assert_eq!(rig.block(200.0, 100), [(1, 0), (2, 30), (3, 99)]);
    rig.add(250.0, 4, 250.0);
    assert_eq!(rig.block(300.0, 100), [(4, 50)]);
    assert_eq!(rig.block(400.0, 100), []);
}

#[test]
fn b4_late_messages_land_at_the_start_of_the_block() {
    let mut rig = Rig::new(64);
    rig.add(10.0, 1, 10.0); // sets the clocks
    rig.block(100.0, 100);
    rig.block(200.0, 100);
    // It happened at 150 but arrives only at 220.
    rig.add(220.0, 2, 150.0);
    rig.add(260.0, 3, 260.0);
    assert_eq!(rig.block(300.0, 100), [(2, 0), (3, 60)]);
}

#[test]
fn b4_a_backlog_is_compressed_into_the_block_syrp_choice() {
    let mut rig = Rig::new(64);
    rig.block(0.0, 100);
    for (note, time) in [(1, 100.0), (2, 300.0), (3, 498.0)] {
        rig.add(time, note, time);
    }
    // 500 ms in a block of 100 ms. JUCE 9.0.4 puts them at a fifth of their times too.
    assert_eq!(rig.block(500.0, 100), [(1, 20), (2, 60), (3, 99)]);
    rig.add(550.0, 4, 550.0);
    assert_eq!(rig.block(600.0, 100), [(4, 50)]); // back to normal
    // A reset counts as a block, and a much shorter block still loses nothing.
    rig.time.store(0.7, Ordering::SeqCst);
    rig.reader.reset(RATE);
    rig.add(750.0, 5, 750.0);
    rig.add(790.0, 6, 790.0);
    assert_eq!(rig.block(800.0, 10), [(5, 5), (6, 9)]);
}

#[test]
fn b4_the_clock_of_the_backend_does_not_matter() {
    // The backend's clock is far ahead, starts elsewhere or runs a little slower or faster.
    for (start, speed) in [
        (0.0, 1.0),
        (9e8, 1.0),
        (-500.0, 1.0),
        (50.0, 0.9998),
        (50.0, 1.0002),
    ] {
        let mut rig = Rig::new(64);
        for block in 0..2000 {
            let begin = f64::from(block) * 100.0;
            for (note, at) in [(1, 20.0), (2, 70.0)] {
                rig.add(begin + at, note, start + (begin + at) * speed);
            }
            let events = rig.block(begin + 100.0, 100);
            let offsets = [(1, 20), (2, 70)];
            for ((note, offset), (expected, at)) in events.into_iter().zip(offsets) {
                assert_eq!(note, expected);
                assert!(
                    offset.abs_diff(at) <= 1,
                    "{start} {speed} {block}: {offset} for {at}"
                );
            }
        }
    }
}

#[test]
fn b4_delays_on_the_way_are_corrected_by_the_timestamps() {
    let mut rig = Rig::new(64);
    rig.block(0.0, 100);
    rig.add(10.0, 1, 1010.0); // the least delay
    rig.add(65.0, 2, 1030.0);
    rig.add(66.0, 3, 1060.0);
    assert_eq!(rig.block(100.0, 100), [(1, 10), (2, 30), (3, 60)]);
}

#[test]
fn b4_messages_without_a_timestamp_count_from_their_arrival() {
    let mut rig = Rig::new(64);
    // A keyboard on the screen next to a real one.
    for block in 0..20 {
        let begin = f64::from(block) * 1000.0;
        rig.block(begin, 100);
        rig.block(begin + 900.0, 100);
        rig.add(begin + 910.0, 1, 5000.0 + begin + 910.0);
        rig.add(begin + 930.0, 2, 0.0);
        rig.add(begin + 960.0, 3, 5000.0 + begin + 960.0);
        assert_eq!(
            rig.block(begin + 1000.0, 100),
            [(1, 10), (2, 30), (3, 60)],
            "{block}"
        );
    }
    // Nonsense for a timestamp.
    rig.add(20_020.0, 4, f64::NAN);
    rig.add(20_040.0, 5, f64::INFINITY);
    assert_eq!(rig.block(20_100.0, 100), [(4, 20), (5, 40)]);
}

#[test]
fn b4_a_full_queue_drops_the_newest_syrp_choice() {
    let mut rig = Rig::new(3);
    for number in 1..=3 {
        rig.add(0.0, number, 0.0);
    }
    assert!(!rig.collector.add_message_to_queue(&note(4)));
    assert_eq!(rig.collector.dropped_messages(), 1);
    assert_eq!(rig.block(10.0, 10), [(1, 0), (2, 0), (3, 0)]);
    rig.add(10.0, 5, 10.0);
    assert_eq!(rig.block(20.0, 10), [(5, 0)]);

    // A block without room loses messages too, and says so.
    rig.add(20.0, 6, 20.0);
    let mut small = MidiBuffer::with_capacity(0, 0);
    syrp_rt::no_alloc(|| rig.reader.remove_next_block_of_messages(&mut small, 10));
    assert_eq!(rig.collector.dropped_messages(), 2);
}

#[test]
fn b4_long_messages_arrive_whole_or_not_at_all() {
    let sysex = |length: u8| {
        let data: Vec<u8> = (0..length).collect();
        MidiMessage::sysex(&data).unwrap()
    };
    let mut rig = Rig::new(4); // 64 bytes
    for _ in 0..10 {
        assert!(rig.collector.add_message_to_queue(&sysex(40))); // three chunks
        assert!(!rig.collector.add_message_to_queue(&sysex(20))); // two do not fit
        assert!(rig.collector.add_message_to_queue(&note(1)));
        let mut block = MidiBuffer::with_capacity(8, 256);
        syrp_rt::no_alloc(|| rig.reader.remove_next_block_of_messages(&mut block, 10));
        let messages: Vec<_> = block.iter().map(|e| e.as_slice().to_vec()).collect();
        assert_eq!(messages, [sysex(40).bytes(), note(1).bytes()]);
    }
    assert!(!rig.collector.add_message_to_queue(&sysex(100))); // never fits
}

#[test]
fn b4_reset_clears_the_queue_and_changes_the_rate() {
    let mut rig = Rig::new(64);
    rig.block(0.0, 100);
    rig.add(10.0, 1, 10.0);
    syrp_rt::no_alloc(|| rig.reader.reset(2.0 * RATE));
    assert_eq!(rig.block(100.0, 200), []);
    rig.add(150.0, 2, 150.0);
    assert_eq!(rig.block(200.0, 200), [(2, 100)]);
    assert_eq!(rig.block(300.0, 0), []);
}

#[test]
fn b4_several_threads_add_while_one_reads() {
    const EACH: u32 = 20_000;
    let (collector, mut reader) = MidiMessageCollector::with_capacity(64);
    let threads = [1, 2, 3].map(|channel| {
        let collector = collector.clone();
        thread::spawn(move || {
            for i in 0..EACH {
                let (high, low) = ((i / 128 % 128) as u8, (i % 128) as u8);
                let message = match i % 5 {
                    // Spans two chunks.
                    0 => MidiMessage::sysex(&[&[channel, high, low][..], &[7; 20]].concat()),
                    _ => MidiMessage::controller(channel, high, low),
                };
                while !collector.add_message_to_queue(message.as_ref().unwrap()) {
                    thread::yield_now();
                }
            }
        })
    });
    let mut next = [0; 3];
    let mut block = MidiBuffer::with_capacity(64, 4096);
    while next != [EACH; 3] {
        block.clear();
        syrp_rt::no_alloc(|| reader.remove_next_block_of_messages(&mut block, 32));
        for event in &block {
            assert!(event.sample_offset() < 32);
            let (channel, high, low) = match event.sysex_data() {
                Some(data) => {
                    assert_eq!(data[3..], [7; 20]);
                    (data[0], data[1], data[2])
                }
                None => {
                    let number = event.controller_number().unwrap();
                    (
                        event.channel().unwrap(),
                        number,
                        event.controller_value().unwrap(),
                    )
                }
            };
            let expected = &mut next[usize::from(channel) - 1];
            assert_eq!(
                u32::from(high) * 128 + u32::from(low),
                *expected % (128 * 128)
            );
            *expected += 1;
        }
    }
    for thread in threads {
        thread.join().unwrap();
    }
}
