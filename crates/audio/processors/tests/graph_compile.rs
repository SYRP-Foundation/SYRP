// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.3-04 B3 and B4: preparing nodes, compiling in the background and swapping plans.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;

use syrp_audio_api::{AudioBlockMut, BusLayout, ChannelSet, LayoutResponse, ProcessConfig};
use syrp_error::Diagnostic;
use syrp_loop_api::{ManualLoop, MessageThread};
use syrp_plugin_api::{
    ParamChanges, Params, PluginError, PrepareCtx, ProcessIo, Processor, RtCtx, Tail,
};
use syrp_processors::{
    Connection, EventIo, GraphError, GraphProcessor, IoNode, NodeId, ProcessorError,
    ProcessorGraph, ProcessorRuntime,
};

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

/// What happened to a `Probe`, and what it is to do.
#[derive(Default)]
struct Shared {
    latency: AtomicU32,
    fails: AtomicU32,
    /// The thread and sample rate of each `prepare`.
    prepared: Mutex<Vec<(ThreadId, f64)>>,
    dropped: Mutex<Option<ThreadId>>,
    /// Taken by the first `prepare`, which then waits for a message.
    gate: Mutex<Option<Receiver<()>>>,
}

struct Probe(Arc<Shared>);

impl Processor for Probe {
    fn supports_layout(&self, _: &BusLayout) -> LayoutResponse {
        LayoutResponse::Accepted
    }

    fn prepare(
        &mut self,
        config: &ProcessConfig,
        _: &mut PrepareCtx<'_>,
    ) -> Result<(), PluginError> {
        let call = (std::thread::current().id(), config.sample_rate());
        self.0.prepared.lock().unwrap().push(call);
        let gate = self.0.gate.lock().unwrap().take();
        if let Some(gate) = gate {
            gate.recv().unwrap();
        }
        if self.0.fails.load(Ordering::Relaxed) > 0 {
            return Err(PluginError::PrepareFailed);
        }
        Ok(())
    }

    fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {}

    fn latency_samples(&self) -> u32 {
        self.0.latency.load(Ordering::Relaxed)
    }

    fn tail(&self) -> Tail {
        Tail::Samples(7)
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        *self.0.dropped.lock().unwrap() = Some(std::thread::current().id());
    }
}

/// A graph with an audio input and output, and its processor in a runtime.
struct Setup<'a, 'b> {
    mt: &'a MessageThread<'b>,
    graph: ProcessorGraph,
    host: ProcessorRuntime<GraphProcessor>,
    output: NodeId,
}

const CONFIG: f64 = 48_000.0;

impl Setup<'_, '_> {
    /// Adds a probe that feeds the output.
    fn probe(&mut self) -> (NodeId, Arc<Shared>) {
        let shared = Arc::new(Shared::default());
        let probe = Box::new(Probe(Arc::clone(&shared)));
        let id = self.graph.add(self.mt, probe).unwrap();
        let wire = Connection::audio(id, 0, self.output, 0);
        self.graph.connect(self.mt, wire).unwrap();
        (id, shared)
    }

    fn prepare(&mut self) {
        let config = ProcessConfig::new(CONFIG, 32).unwrap();
        self.host.prepare(&config).unwrap();
    }

    /// One block on another thread, as the audio thread; checks that nothing is dropped there.
    fn render(&mut self) {
        let host = &mut self.host;
        std::thread::scope(|scope| {
            scope.spawn(move || {
                let mut data = [0.0f32; 64];
                let audio = AudioBlockMut::new(&mut data, 2, 32, 32).unwrap();
                let changes = ParamChanges::new();
                host.process_f32(audio, 2, EventIo::none(), &changes, None)
                    .unwrap();
            });
        });
    }
}

fn setup(test: impl FnOnce(&mut Setup<'_, '_>)) {
    ManualLoop::new().with_token(|mt| {
        let mut graph = ProcessorGraph::new(mt);
        graph.add_io(mt, IoNode::audio_input());
        let output = graph.add_io(mt, IoNode::audio_output());
        let host = ProcessorRuntime::new(graph.create_processor(mt).unwrap()).unwrap();
        test(&mut Setup {
            mt,
            graph,
            host,
            output,
        });
    });
}

#[test]
fn b3_new_nodes_are_prepared_on_the_worker_and_only_once() {
    setup(|s| {
        let here = std::thread::current().id();
        let (_, first) = s.probe();
        s.graph.compile_now(s.mt).unwrap();
        // There is nothing to prepare for yet.
        assert!(first.prepared.lock().unwrap().is_empty());
        s.prepare();
        assert_eq!(*first.prepared.lock().unwrap(), [(here, CONFIG)]);
        assert!(!s.graph.needs_compile());

        let (_, second) = s.probe();
        let ticket = s.graph.compile_async(s.mt);
        assert_eq!(ticket.wait(None), Some(Ok(())));
        assert_eq!(ticket.result(), Some(Ok(())));
        assert!(!s.graph.needs_compile());
        let prepared = second.prepared.lock().unwrap().clone();
        assert_eq!(prepared.len(), 1);
        assert_ne!(prepared[0].0, here);
        assert_eq!(first.prepared.lock().unwrap().len(), 1);

        // Another configuration is for every node.
        let config = ProcessConfig::new(96_000.0, 32).unwrap();
        s.host.prepare(&config).unwrap();
        for probe in [&first, &second] {
            assert_eq!(
                probe.prepared.lock().unwrap().last(),
                Some(&(here, 96_000.0))
            );
        }
    });
}

#[test]
fn b3_edits_during_a_compile_wait_for_the_next_ticket() {
    setup(|s| {
        s.prepare();
        let (_, probe) = s.probe();
        let (open, gate): (Sender<()>, _) = channel();
        *probe.gate.lock().unwrap() = Some(gate);
        let first = s.graph.compile_async(s.mt);
        assert_eq!(first.result(), None);

        let (late, _) = s.probe();
        let second = s.graph.compile_async(s.mt);
        open.send(()).unwrap();
        assert_eq!(first.wait(None), Some(Ok(())));
        assert_eq!(second.wait(None), Some(Ok(())));
        assert!(!s.graph.needs_compile());
        let levels = s.graph.plan().unwrap().levels();
        assert!(levels[0].contains(&late));
    });
}

#[test]
fn b3_an_older_compile_never_replaces_a_newer_one() {
    setup(|s| {
        s.prepare();
        let (_, probe) = s.probe();
        let (open, gate): (Sender<()>, _) = channel();
        *probe.gate.lock().unwrap() = Some(gate);
        // The first compile holds the worker, so the second one waits in line.
        let first = s.graph.compile_async(s.mt);
        let second = s.graph.compile_async(s.mt);
        let (late, _) = s.probe();
        open.send(()).unwrap();
        s.graph.compile_now(s.mt).unwrap();
        assert_eq!(first.wait(None), Some(Ok(())));
        assert_eq!(second.wait(None), Some(Ok(())));
        assert!(s.graph.plan().unwrap().levels()[0].contains(&late));
    });
}

#[test]
fn b3_a_node_that_cannot_be_prepared_keeps_the_last_plan() {
    setup(|s| {
        s.prepare();
        let before = s.graph.plan().unwrap().describe();
        let (id, probe) = s.probe();
        probe.fails.store(1, Ordering::Relaxed);
        let error = s.graph.compile_async(s.mt).wait(None).unwrap().unwrap_err();
        assert!(matches!(error, GraphError::PrepareFailed { node, .. } if node == id));
        assert_eq!(error.code().as_str(), "SYRP-PROCESSOR-0107");
        assert!(s.graph.needs_compile());
        assert_eq!(s.graph.plan().unwrap().describe(), before);

        // The host hears of it with the processor's own error.
        let config = ProcessConfig::new(CONFIG, 32).unwrap();
        let error = s.host.prepare(&config).unwrap_err();
        assert_eq!(error, ProcessorError::Plugin(PluginError::PrepareFailed));

        probe.fails.store(0, Ordering::Relaxed);
        s.prepare();
        assert!(!s.graph.needs_compile());
    });
}

#[test]
fn b3_dropping_the_graph_cancels_waiting_compiles() {
    setup(|s| {
        s.prepare();
        let (_, probe) = s.probe();
        let (open, gate): (Sender<()>, _) = channel();
        *probe.gate.lock().unwrap() = Some(gate);
        let first = s.graph.compile_async(s.mt);
        while probe.prepared.lock().unwrap().is_empty() {
            std::thread::yield_now();
        }
        let second = s.graph.compile_async(s.mt);
        let opener = std::thread::spawn(move || {
            assert_eq!(second.wait(None), Some(Err(GraphError::CompileCancelled)));
            open.send(()).unwrap();
        });
        drop(std::mem::replace(&mut s.graph, ProcessorGraph::new(s.mt)));
        opener.join().unwrap();
        assert_eq!(first.result(), Some(Ok(())));
        s.render();
    });
}

#[test]
fn b3_nodes_are_dropped_here_when_the_graph_goes_during_a_compile() {
    // Whether the compile is still running cannot be told from outside, hence many rounds
    // with a graph that takes a while.
    for round in 0..50 {
        ManualLoop::new().with_token(|mt| {
            let mut graph = ProcessorGraph::new(mt);
            let probe = Arc::new(Shared::default());
            let mut last = graph.add(mt, Box::new(Probe(Arc::clone(&probe)))).unwrap();
            for _ in 0..100 {
                let next = graph.add(mt, Box::new(Probe(Arc::default()))).unwrap();
                graph
                    .connect(mt, Connection::audio(last, 0, next, 0))
                    .unwrap();
                last = next;
            }
            let ticket = graph.compile_async(mt);
            std::thread::sleep(std::time::Duration::from_micros(20 * round));
            drop(graph);
            assert!(ticket.result().is_some());
            let here = std::thread::current().id();
            assert_eq!(*probe.dropped.lock().unwrap(), Some(here), "round {round}");
        });
    }
}

#[test]
fn b3_removed_nodes_are_dropped_here_once_no_plan_has_them() {
    setup(|s| {
        let (id, probe) = s.probe();
        s.prepare();
        s.graph.remove(s.mt, id);
        s.graph.compile_async(s.mt).wait(None).unwrap().unwrap();
        s.graph.dispatch_changes(s.mt);
        // The audio thread has not picked up the new plan yet.
        assert_eq!(*probe.dropped.lock().unwrap(), None);
        s.render();
        assert_eq!(*probe.dropped.lock().unwrap(), None);
        s.graph.dispatch_changes(s.mt);
        let here = std::thread::current().id();
        assert_eq!(*probe.dropped.lock().unwrap(), Some(here));
    });
}

#[test]
fn b3_a_new_node_layout_is_prepared_again() {
    setup(|s| {
        let (id, probe) = s.probe();
        s.prepare();
        let runtime = s
            .graph
            .with_runtime::<dyn Processor, _>(s.mt, id, |runtime| {
                runtime.set_bypassed(false);
            });
        assert!(runtime.is_some() && !s.graph.needs_compile());

        let mono = BusLayout::new().with_output("Out", ChannelSet::mono());
        let changed = s
            .graph
            .with_runtime::<dyn Processor, _>(s.mt, id, |runtime| {
                runtime.release();
                runtime.set_layout(&mono)
            });
        assert_eq!(changed, Some(Ok(mono)));
        assert!(s.graph.needs_compile());
        s.graph.compile_now(s.mt).unwrap();
        assert_eq!(probe.prepared.lock().unwrap().len(), 2);
    });
}

#[test]
fn b4_a_new_latency_calls_for_a_compile_and_reaches_the_host() {
    setup(|s| {
        let (id, probe) = s.probe();
        probe.latency.store(16, Ordering::Relaxed);
        s.prepare();
        assert_eq!(s.host.latency_samples(), 16);
        assert_eq!(s.host.tail(), Tail::Samples(7));
        // `prepare` settled this latency, so it is no news.
        s.graph.dispatch_changes(s.mt);
        assert!(!s.graph.needs_compile());

        probe.latency.store(64, Ordering::Relaxed);
        s.graph
            .with_runtime::<dyn Processor, _>(s.mt, id, |runtime| runtime.publish_details());
        assert!(s.graph.needs_compile());
        s.graph.compile_async(s.mt).wait(None).unwrap().unwrap();
        assert_eq!(
            (s.graph.latency_samples(), s.host.latency_samples()),
            (64, 16)
        );
        s.render();
        assert_eq!(s.host.latency_samples(), 64);
        assert_eq!(probe.prepared.lock().unwrap().len(), 1);
    });
}
