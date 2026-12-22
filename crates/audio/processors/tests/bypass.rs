// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B4: bypass, with and without a bypass parameter. `GuardedAllocator` as in `process.rs`.

use syrp_audio_api::{AudioBlockMut, BusLayout, ChannelSet, Precision, ProcessConfig};
use syrp_plugin_api::{
    ParamChanges, ParamIndex, ParamLayout, ParamRange, ParamSpec, Params, PluginError, PrepareCtx,
    ProcessIo, Processor, RtCtx,
};
use syrp_processors::{EventIo, ProcessorError, ProcessorRuntime};

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

/// Delays its input by `latency` and negates it, so wet and dry are easy to tell apart.
struct Late {
    latency: u32,
    reported: u32,
    has_param: bool,
    layout: BusLayout,
    history: Vec<Vec<f32>>,
    calls: u32,
}

impl Late {
    fn new(latency: u32) -> Self {
        let (mono, stereo) = (ChannelSet::mono(), ChannelSet::stereo());
        let layout = BusLayout::new()
            .with_input("In", mono)
            .with_output("Out", stereo);
        Late {
            latency,
            reported: latency,
            has_param: false,
            layout,
            history: Vec::new(),
            calls: 0,
        }
    }
}

impl Processor for Late {
    fn register_params(&mut self, layout: &mut ParamLayout) -> Result<(), PluginError> {
        let on_off = ParamRange::new(0.0, 1.0).with_step(1.0);
        layout.register(ParamSpec::new("bypass", "Bypass", on_off))?;
        Ok(())
    }

    fn default_layout(&self) -> BusLayout {
        self.layout.clone()
    }

    fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> {
        self.history = vec![vec![0.0; self.latency as usize]; 2];
        Ok(())
    }

    fn process(&mut self, io: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {
        self.calls += 1;
        let inputs = io.input_channels();
        let mut audio = io.audio_f32().unwrap();
        for (ch, history) in self.history.iter_mut().enumerate() {
            for sample in audio.channel_mut(ch) {
                let dry = if ch < inputs { *sample } else { 0.0 };
                let shift = 1.min(history.len());
                history.rotate_left(shift);
                let late = history
                    .last_mut()
                    .map_or(dry, |last| std::mem::replace(last, dry));
                *sample = -late;
            }
        }
    }

    fn latency_samples(&self) -> u32 {
        self.reported
    }

    fn bypass_param(&self) -> Option<ParamIndex> {
        self.has_param.then_some(ParamIndex::new(0))
    }
}

fn prepared(processor: Late, block: usize) -> ProcessorRuntime<Late> {
    let mut runtime = ProcessorRuntime::new(processor).unwrap();
    runtime
        .prepare(&ProcessConfig::new(48_000.0, block).unwrap())
        .unwrap();
    runtime
}

/// Feeds the ramp `from + 1, from + 2, ...` and returns the two output channels.
fn ramp(runtime: &mut ProcessorRuntime<Late>, from: usize, frames: usize) -> [Vec<f32>; 2] {
    let mut data = vec![99.0f32; 2 * frames];
    (0..frames).for_each(|i| data[i] = (from + i + 1) as f32);
    let audio = AudioBlockMut::new(&mut data, 2, frames, frames).unwrap();
    let none = ParamChanges::new();
    runtime
        .process_f32(audio, 1, EventIo::none(), &none, None)
        .unwrap();
    let right = data.split_off(frames);
    [data, right]
}

#[test]
fn b4_bypass_never_shifts_timing() {
    // Latencies below, at and above the block size; blocks of uneven sizes, one oversized.
    for latency in [0, 1, 3, 8, 21] {
        let mut runtime = prepared(Late::new(latency), 8);
        let mut at = 0;
        for (block, bypassed) in [
            (5, false),
            (8, true),
            (3, true),
            (8, false),
            (19, true),
            (1, true),
        ] {
            runtime.set_bypassed(bypassed);
            let [left, right] = ramp(&mut runtime, at, block);
            for (i, sample) in left.iter().enumerate() {
                let late = (at + i + 1).saturating_sub(latency as usize) as f32;
                // The processor misses the bypassed blocks, so only its sign is checked there.
                if bypassed {
                    assert_eq!(*sample, late, "latency {latency}, frame {}", at + i);
                } else {
                    assert!(*sample <= 0.0);
                }
            }
            assert_eq!(
                right,
                vec![if bypassed { 0.0 } else { -0.0 }; block],
                "no matching input"
            );
            at += block;
        }
    }
}

#[test]
fn b4_a_delay_line_that_cannot_be_allocated_is_an_error() {
    let mut late = Late::new(0);
    late.reported = u32::MAX;
    let mut runtime = ProcessorRuntime::new(late).unwrap();
    let result = runtime.prepare(&ProcessConfig::new(48_000.0, usize::MAX / 2).unwrap());
    assert_eq!(result, Err(ProcessorError::OutOfMemory));
    assert!(!runtime.is_prepared());
}

#[test]
fn b4_f64_bypass_is_delayed_too() {
    let mut runtime = ProcessorRuntime::new(Late::new(2)).unwrap();
    let config = ProcessConfig::new(48_000.0, 4).unwrap();
    runtime
        .prepare(&config.with_precision(Precision::Double))
        .unwrap();
    runtime.set_bypassed(true);
    let mut data = [1.0f64, 2.0, 3.0, 4.0, 9.0, 9.0, 9.0, 9.0];
    let audio = AudioBlockMut::new(&mut data, 2, 4, 4).unwrap();
    let none = ParamChanges::new();
    runtime
        .process_f64(audio, 1, EventIo::none(), &none, None)
        .unwrap();
    assert_eq!(data, [0.0, 0.0, 1.0, 2.0, 0.0, 0.0, 0.0, 0.0]);
}

#[test]
fn b4_bypass_param_is_written_and_process_keeps_running() {
    let mut late = Late::new(2);
    late.has_param = true;
    let mut runtime = prepared(late, 4);
    let bypass = ParamIndex::new(0);
    runtime.set_bypassed(true);
    assert_eq!(
        (runtime.params().get(bypass), runtime.is_bypassed()),
        (1.0, true)
    );
    let [left, _] = ramp(&mut runtime, 0, 4);
    assert_eq!(
        left,
        [-0.0, -0.0, -1.0, -2.0],
        "the processor decides what bypass does"
    );
    assert_eq!(runtime.processor().calls, 1);
    runtime.params().set(bypass, 0.0);
    assert!(!runtime.is_bypassed(), "the parameter is the truth");
}

#[test]
fn b4_bypass_switches_at_once_syrp_choice() {
    let mut runtime = prepared(Late::new(0), 4);
    let switch = runtime.bypass_switch();
    assert_eq!(ramp(&mut runtime, 0, 2)[0], [-1.0, -2.0]);
    std::thread::spawn(move || switch.set_bypassed(true))
        .join()
        .unwrap();
    assert_eq!(ramp(&mut runtime, 2, 2)[0], [3.0, 4.0], "no fade");
    assert_eq!(runtime.processor().calls, 1);
}

#[test]
fn b4_processors_can_make_up_for_their_own_latency_syrp_choice() {
    let mut runtime = ProcessorRuntime::new(Late::new(2)).unwrap();
    runtime.set_delays_bypass(false);
    runtime
        .prepare(&ProcessConfig::new(48_000.0, 4).unwrap())
        .unwrap();
    runtime.set_bypassed(true);
    assert_eq!(ramp(&mut runtime, 0, 3)[0], [1.0, 2.0, 3.0]);
}
