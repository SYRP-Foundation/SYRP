//! B3: the reader source.

mod common;

use common::{FakeReader, sample};
use syrp_audio_basics::AudioBuffer;
use syrp_audio_basics::sources::{AudioSource, AudioSourceChannelInfo, PositionableAudioSource};
use syrp_format_api::FormatError;
use syrp_formats::ReaderSource;

fn file(channels: u32, length: u64) -> ReaderSource {
    ReaderSource::new(Box::new(FakeReader::new(channels, length)))
}

fn next(source: &mut dyn AudioSource, channels: usize, frames: usize) -> AudioBuffer<f32> {
    let mut out = AudioBuffer::new(channels, frames).unwrap();
    out.as_block_mut().fill(f32::NAN);
    source.get_next_audio_block(&mut AudioSourceChannelInfo::whole(out.as_block_mut()));
    out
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
