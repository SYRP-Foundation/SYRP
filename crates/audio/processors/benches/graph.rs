// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.3-04 B8: how long a graph of 200 nodes takes to compile and to render. The times are
//! printed, not checked: run `cargo bench -p syrp-processors --bench graph`.

use std::hint::black_box;
use std::time::{Duration, Instant};

use syrp_audio_api::{AudioBlockMut, ProcessConfig};
use syrp_loop_api::ManualLoop;
use syrp_plugin_api::{ParamChanges, Params, PluginError, PrepareCtx, ProcessIo, Processor, RtCtx};
use syrp_processors::{Connection, EventIo, IoNode, ProcessorGraph, ProcessorRuntime};

/// Twenty rows of ten gains, each fed by two of the row before, between an input and an output.
const ROWS: usize = 20;
const LANES: usize = 10;
const FRAMES: usize = 512;
const RATE: f64 = 48_000.0;
const COMPILES: usize = 100;
const BLOCKS: usize = 2_000;

/// Its latency differs between neighbours, so that the graph needs delay lines.
struct Gain(u32);

impl Processor for Gain {
    fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> {
        Ok(())
    }

    fn latency_samples(&self) -> u32 {
        self.0
    }

    fn process(&mut self, io: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {
        if let Some(mut audio) = io.audio_f32() {
            for channel in audio.split_channels_mut() {
                channel.iter_mut().for_each(|x| *x *= 0.5);
            }
        }
    }
}

/// The median of `runs` calls.
fn time(runs: usize, mut f: impl FnMut()) -> Duration {
    let mut times: Vec<_> = (0..runs)
        .map(|_| {
            let start = Instant::now();
            f();
            start.elapsed()
        })
        .collect();
    times.sort_unstable();
    times[runs / 2]
}

fn main() {
    ManualLoop::new().with_token(|mt| {
        let mut graph = ProcessorGraph::new(mt);
        let mut row = vec![graph.add_io(mt, IoNode::audio_input()); LANES];
        for _ in 0..ROWS {
            let next: Vec<_> = (0..LANES)
                .map(|lane| {
                    let gain = Gain(lane as u32 % 3 * 16);
                    graph
                        .add(mt, Box::new(gain))
                        .expect("a gain has no parameters")
                })
                .collect();
            for (lane, to) in next.iter().enumerate() {
                for from in [row[lane], row[(lane + 1) % LANES]] {
                    for ch in 0..2 {
                        // The first row has only one node to be fed by.
                        let _ = graph.connect(mt, Connection::audio(from, ch, *to, ch));
                    }
                }
            }
            row = next;
        }
        let output = graph.add_io(mt, IoNode::audio_output());
        for from in row {
            for ch in 0..2 {
                let wire = Connection::audio(from, ch, output, ch);
                graph.connect(mt, wire).expect("the output is new");
            }
        }

        let processor = graph.create_processor(mt).expect("the first processor");
        let mut host = ProcessorRuntime::new(processor).expect("no parameters");
        let config = ProcessConfig::new(RATE, FRAMES).expect("a valid configuration");
        host.prepare(&config).expect("gains always prepare");
        let mut data: Vec<f32> = (0..2 * FRAMES).map(|i| (i % 100) as f32 / 100.0).collect();
        let changes = ParamChanges::new();
        let input = data.clone();
        let mut render = |host: &mut ProcessorRuntime<_>| {
            data.copy_from_slice(&input);
            let audio = AudioBlockMut::new(&mut data, 2, FRAMES, FRAMES).expect("two channels");
            host.process_f32(audio, 2, EventIo::none(), &changes, None)
                .expect("a prepared graph");
            black_box(&data);
        };

        let compile = time(COMPILES, || {
            // Moving a wire away and back asks for a new plan.
            let wire = graph.connections()[0];
            graph.disconnect(mt, wire);
            graph.connect(mt, wire).expect("it was there before");
            graph.compile_now(mt).expect("gains always prepare");
            render(&mut host);
        });
        let block = time(BLOCKS, || render(&mut host));
        let plan = graph.plan().expect("compiled above");
        let budget = FRAMES as f64 / RATE;
        println!(
            "{} nodes, {} connections, {} slots, {} samples of latency",
            graph.nodes().len(),
            graph.connections().len(),
            plan.slot_count(),
            plan.latency_samples(),
        );
        println!("edit, compile and first block: {compile:?} (median of {COMPILES})");
        println!(
            "one block of {FRAMES} frames: {block:?} (median of {BLOCKS}), {:.2} % of its length",
            block.as_secs_f64() / budget * 100.0
        );
    });
}
