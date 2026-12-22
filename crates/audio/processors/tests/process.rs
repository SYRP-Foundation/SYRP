// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3 and the processing half of B1: blocks in both precisions, changes, events, splitting.
//!
//! `GuardedAllocator` is installed and the runtime calls processors inside `no_alloc`, so every
//! test here also proves that its `process` calls do not allocate.

use std::hint::black_box;

use syrp_audio_api::{AudioBlockMut, PlayHeadInfo, Precision, ProcessConfig};
use syrp_error::Diagnostic;
use syrp_midi::{MidiBuffer, MidiData, UmpBuffer, UmpPacket};
use syrp_plugin_api::{
    ParamChange, ParamChanges, ParamIndex, ParamLayout, ParamRange, ParamSpec, Params, PluginError,
    PrepareCtx, ProcessIo, Processor, RtCtx,
};
use syrp_processors::{EventIo, ProcessorError, ProcessorRuntime};

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

const GAIN: ParamIndex = ParamIndex::new(0);

/// What `Gain` saw in one `process` call.
#[derive(Debug, Clone, PartialEq, Default)]
struct Seen {
    frames: usize,
    gain: f32,
    /// Offsets of the changes, MIDI and UMP events, in that order.
    offsets: Vec<u32>,
    position: Option<(i64, f64, u64)>,
}

/// Multiplies by a parameter, echoes its events and records each call.
struct Gain {
    double: bool,
    allocates: bool,
    prepared: Option<Precision>,
    seen: Vec<Seen>,
}

impl Gain {
    fn new(double: bool) -> Self {
        let seen = Vec::new();
        Gain {
            double,
            allocates: false,
            prepared: None,
            seen,
        }
    }
}

impl Processor for Gain {
    fn register_params(&mut self, layout: &mut ParamLayout) -> Result<(), PluginError> {
        let range = ParamRange::new(0.0, 2.0);
        layout.register(ParamSpec::new("gain", "Gain", range).with_default(0.5))?;
        Ok(())
    }

    fn prepare(
        &mut self,
        config: &ProcessConfig,
        _: &mut PrepareCtx<'_>,
    ) -> Result<(), PluginError> {
        self.prepared = Some(config.precision());
        // Room to record without allocating.
        self.seen = Vec::with_capacity(16);
        self.seen.resize_with(16, || Seen {
            offsets: Vec::with_capacity(16),
            ..Seen::default()
        });
        self.seen.reverse();
        Ok(())
    }

    fn supports_double_precision(&self) -> bool {
        self.double
    }

    fn process(&mut self, io: &mut ProcessIo<'_>, params: &Params, rt: &mut RtCtx<'_>) {
        if self.allocates {
            black_box(Box::new(1u8));
        }
        let gain = params.get(GAIN);
        if let Some(mut audio) = io.audio_f32() {
            audio
                .split_channels_mut()
                .flatten()
                .for_each(|s| *s *= gain);
        } else if let Some(mut audio) = io.audio_f64() {
            audio
                .split_channels_mut()
                .flatten()
                .for_each(|s| *s *= f64::from(gain));
        }
        let free = self.seen.iter().position(|s| s.gain == 0.0).unwrap();
        let seen = &mut self.seen[free];
        (seen.frames, seen.gain) = (io.frames(), gain);
        seen.offsets
            .extend(io.param_changes().iter().map(|c| c.sample_offset()));
        if let Some(input) = io.midi_in() {
            for event in input {
                seen.offsets.push(event.sample_offset());
                let output = io.midi_out().unwrap();
                output
                    .try_add_event(event.bytes(), event.sample_offset())
                    .unwrap();
            }
        }
        if let Some(input) = io.ump_in() {
            for event in input {
                seen.offsets.push(event.sample_offset());
                let output = io.ump_out().unwrap();
                output
                    .try_add(event.packet(), event.sample_offset())
                    .unwrap();
            }
        }
        seen.position = rt.play_head().map(|p| {
            let ppq = p.ppq_position().unwrap();
            (p.sample_position().unwrap(), ppq, p.host_time_ns().unwrap())
        });
    }
}

fn prepared(double_processor: bool, precision: Precision, block: usize) -> ProcessorRuntime<Gain> {
    let mut runtime = ProcessorRuntime::new(Gain::new(double_processor)).unwrap();
    let config = ProcessConfig::new(48_000.0, block).unwrap();
    runtime.prepare(&config.with_precision(precision)).unwrap();
    runtime
}

fn calls(runtime: &ProcessorRuntime<Gain>) -> Vec<Seen> {
    let seen = runtime.processor().seen.iter();
    seen.filter(|s| s.gain != 0.0).cloned().collect()
}

fn changes(list: &[(u32, u32, f32)]) -> ParamChanges {
    let mut changes = ParamChanges::with_capacity(list.len()).unwrap();
    for &(offset, index, value) in list {
        let change = ParamChange::new(offset, ParamIndex::new(index), value);
        changes.try_push(change).unwrap();
    }
    changes
}

#[test]
fn b1_process_while_released_is_an_error_and_touches_nothing() {
    let mut runtime = ProcessorRuntime::new(Gain::new(false)).unwrap();
    let mut data = [1.0f32; 8];
    let edits = changes(&[(0, 0, 2.0)]);
    for _ in 0..2 {
        let audio = AudioBlockMut::new(&mut data, 2, 4, 4).unwrap();
        let result = runtime.process_f32(audio, 2, EventIo::none(), &edits, None);
        assert_eq!(result, Err(ProcessorError::NotPrepared));
        assert_eq!(result.unwrap_err().code().as_str(), "SYRP-PROCESSOR-0003");
        assert_eq!((data, runtime.params().get(GAIN)), ([1.0; 8], 0.5));
        runtime
            .prepare(&ProcessConfig::new(48_000.0, 4).unwrap())
            .unwrap();
        runtime.release();
    }
}

#[test]
fn b3_f32_blocks_run_in_place_with_changes_applied_first() {
    let mut runtime = prepared(false, Precision::Single, 8);
    // Out of range, NaN-free, and an unknown parameter: 9.0 is limited to 2.0.
    let edits = changes(&[(1, 0, 1.5), (3, 7, 1.0), (6, 0, 9.0)]);
    // One channel more than the layout: it stays as it is.
    let mut data = [1.0f32; 24];
    let audio = AudioBlockMut::new(&mut data, 3, 8, 8).unwrap();
    runtime
        .process_f32(audio, 2, EventIo::none(), &edits, None)
        .unwrap();
    assert_eq!(data[..16], [2.0; 16]);
    assert_eq!(data[16..], [1.0; 8]);
    assert_eq!(runtime.params().get(GAIN), 2.0);
    let seen = calls(&runtime);
    assert_eq!(
        (seen.len(), &seen[0].offsets[..]),
        (1, &[1, 3, 6][..]),
        "the stream as sent"
    );
}

#[test]
fn b3_f64_blocks_run_natively_when_supported() {
    let mut runtime = prepared(true, Precision::Double, 4);
    assert_eq!(runtime.processor().prepared, Some(Precision::Double));
    let fine = 1.0 + 1e-12; // lost in f32
    let mut data = [fine; 8];
    let audio = AudioBlockMut::new(&mut data, 2, 4, 4).unwrap();
    runtime
        .process_f64(audio, 2, EventIo::none(), &ParamChanges::new(), None)
        .unwrap();
    assert_eq!(data, [fine * 0.5; 8]);
}

#[test]
fn b3_f64_blocks_are_converted_for_single_precision_processors_syrp_choice() {
    let mut runtime = prepared(false, Precision::Double, 4);
    assert_eq!(runtime.processor().prepared, Some(Precision::Single));
    assert_eq!(runtime.config().unwrap().precision(), Precision::Double);
    // Ten frames also exercise splitting. The third channel is beyond the layout.
    let mut data = [0.1f64; 30];
    let audio = AudioBlockMut::new(&mut data, 3, 10, 10).unwrap();
    runtime
        .process_f64(audio, 2, EventIo::none(), &ParamChanges::new(), None)
        .unwrap();
    assert_eq!(data[..20], [f64::from(0.1f32 * 0.5); 20]);
    assert_eq!(data[20..], [0.1; 10]);
    let frames: Vec<usize> = calls(&runtime).iter().map(|s| s.frames).collect();
    assert_eq!(frames, [4, 4, 2]);
}

#[test]
fn b3_long_blocks_are_split_with_everything_rebased() {
    let mut runtime = prepared(false, Precision::Single, 4);
    let edits = changes(&[(0, 0, 1.0), (4, 0, 2.0), (9, 0, 0.25), (50, 0, 0.75)]);
    let (mut midi, mut midi_out) = (MidiBuffer::new(), MidiBuffer::with_capacity(8, 64));
    let (mut ump, mut ump_out) = (UmpBuffer::new(), UmpBuffer::with_capacity(8, 64));
    for offset in [3, 7, 8] {
        midi.add_event(&[0x90, 60, offset as u8], offset).unwrap();
    }
    ump.add(UmpPacket::midi1_channel_voice(0, 0x90, 60, 64).unwrap(), 5)
        .unwrap();
    let head = PlayHeadInfo::new()
        .with_playing(true)
        .with_sample_position(100)
        .with_ppq_position(2.0)
        .with_bpm(120.0)
        .with_host_time_ns(1_000_000);
    let mut data = [1.0f32; 20];
    let audio = AudioBlockMut::new(&mut data, 2, 10, 10).unwrap();
    let events = EventIo::none()
        .with_midi(&midi, &mut midi_out)
        .with_ump(&ump, &mut ump_out);
    runtime
        .process_f32(audio, 2, events, &edits, Some(head))
        .unwrap();

    assert_eq!(
        data[..10],
        [1.0, 1.0, 1.0, 1.0, 2.0, 2.0, 2.0, 2.0, 0.75, 0.75]
    );
    let seen = calls(&runtime);
    let offsets: Vec<&[u32]> = seen.iter().map(|s| &s.offsets[..]).collect();
    // The change past the end of the block arrives with the last part, still past its end.
    assert_eq!(offsets, [&[0, 3][..], &[0, 3, 1], &[1, 42, 0]]);
    let beat = 4.0 / 48_000.0 * 2.0;
    let positions: Vec<_> = seen.iter().map(|s| s.position.unwrap()).collect();
    assert_eq!(positions[0], (100, 2.0, 1_000_000));
    assert_eq!((positions[1].0, positions[1].2), (104, 1_083_333));
    assert!((positions[2].1 - (2.0 + 2.0 * beat)).abs() < 1e-12);
    let list = |buffer: &MidiBuffer| -> Vec<(u32, Vec<u8>)> {
        let events = buffer.iter();
        events
            .map(|e| (e.sample_offset(), e.bytes().to_vec()))
            .collect()
    };
    assert_eq!(
        list(&midi_out),
        list(&midi),
        "back at the offsets in the block"
    );
    assert_eq!(ump_out.first_sample_offset(), Some(5));
}

#[test]
fn b3_a_stopped_transport_does_not_move_within_a_split_block() {
    let mut runtime = prepared(false, Precision::Single, 4);
    let head = PlayHeadInfo::new()
        .with_sample_position(100)
        .with_ppq_position(2.0)
        .with_bpm(120.0)
        .with_host_time_ns(0);
    let mut data = [1.0f32; 16];
    let audio = AudioBlockMut::new(&mut data, 2, 8, 8).unwrap();
    runtime
        .process_f32(audio, 2, EventIo::none(), &ParamChanges::new(), Some(head))
        .unwrap();
    assert_eq!(calls(&runtime)[1].position, Some((100, 2.0, 83_333)));
}

#[test]
fn b3_an_empty_block_still_delivers_changes() {
    let mut runtime = prepared(false, Precision::Single, 4);
    let audio = AudioBlockMut::new(&mut [], 2, 0, 0).unwrap();
    runtime
        .process_f32(audio, 2, EventIo::none(), &changes(&[(0, 0, 1.25)]), None)
        .unwrap();
    assert_eq!(calls(&runtime)[0].gain, 1.25);
}

#[test]
fn b3_refused_blocks_are_untouched() {
    let mut runtime = prepared(false, Precision::Single, 4);
    let mut check = |channels: usize, frames: usize, events: usize, edits: u32| {
        let mut midi = MidiBuffer::new();
        (0..events).for_each(|_| midi.add_event(&[0xF8], 0).unwrap());
        let mut out = MidiBuffer::new();
        let edits: Vec<_> = (0..edits).map(|i| (i, 0, 1.0)).collect();
        let mut data = vec![1.0f32; channels * frames];
        let audio = AudioBlockMut::new(&mut data, channels, frames, frames).unwrap();
        let events = EventIo::none().with_midi(&midi, &mut out);
        let result = runtime.process_f32(audio, 2, events, &changes(&edits), None);
        assert!(data.iter().all(|&s| s == 1.0));
        assert_eq!(runtime.params().get(GAIN), 0.5);
        result.unwrap_err()
    };
    assert_eq!(check(1, 4, 0, 1), ProcessorError::TooFewChannels);
    assert_eq!(check(2, 5, 1025, 0), ProcessorError::TooManyEvents);
    assert_eq!(
        check(2, 5, 0, 9),
        ProcessorError::TooManyEvents,
        "capacity is 8"
    );

    let mut data = [1.0f64; 8];
    let audio = AudioBlockMut::new(&mut data, 2, 4, 4).unwrap();
    let result = runtime.process_f64(audio, 2, EventIo::none(), &ParamChanges::new(), None);
    assert_eq!(result, Err(ProcessorError::PrecisionMismatch));
    assert_eq!(data, [1.0; 8]);
}

#[test]
#[cfg(all(any(target_arch = "x86_64", target_arch = "aarch64"), not(miri)))]
fn b3_denormals_are_flushed_during_the_call_only() {
    let mut runtime = prepared(false, Precision::Single, 1);
    let tiny = f32::MIN_POSITIVE;
    let mut data = [tiny; 2];
    let audio = AudioBlockMut::new(&mut data, 2, 1, 1).unwrap();
    runtime
        .process_f32(audio, 2, EventIo::none(), &ParamChanges::new(), None)
        .unwrap();
    assert_eq!(
        data, [0.0; 2],
        "half the smallest normal value is a denormal"
    );
    assert!(black_box(tiny) * black_box(0.5) > 0.0, "restored");
}

/// Runs itself in a child process, where a processor that allocates must abort.
#[test]
#[cfg(debug_assertions)]
fn b3_processors_run_inside_the_allocation_guard() {
    const CHILD: &str = "SYRP_PROCESSORS_ALLOCATE";
    if std::env::var_os(CHILD).is_some() {
        let mut runtime = prepared(false, Precision::Single, 1);
        runtime.processor_mut().allocates = true;
        let audio = AudioBlockMut::new(&mut [], 2, 0, 0).unwrap();
        let _ = runtime.process_f32(audio, 2, EventIo::none(), &ParamChanges::new(), None);
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "b3_processors_run_inside_the_allocation_guard",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("SYRP-RT-0001"));
}
