//! An in-memory PipeWire daemon for tests: the test plays the data thread and the hardware.

use std::sync::{Arc, Mutex};

use syrp_rt::no_alloc;

use crate::PipeWireError;
use crate::graph::{Class, Feed, Global, Node, Port};
use crate::seam::{Clock, Link, NodeEvents, NodeSpec, PortIo, PwConnection, PwCore, PwNode, lock};

/// A node one of our devices opened.
struct OwnNode {
    id: u32,
    spec: NodeSpec,
    events: NodeEvents,
}

pub(crate) struct State {
    /// The error `connect` returns, if any.
    pub(crate) down: Option<PipeWireError>,
    pub(crate) refuse_nodes: bool,
    /// Accept links but never make them.
    pub(crate) lose_links: bool,
    /// The rate and quantum the graph runs at whatever is asked; `None` grants every request.
    pub(crate) fixed: Option<(u32, u32)>,
    globals: Vec<(u32, Global)>,
    default: Option<String>,
    feeds: Vec<Arc<Feed>>,
    nodes: Vec<OwnNode>,
    next_id: u32,
}

#[derive(Clone)]
pub(crate) struct MockDaemon(Arc<Mutex<State>>);

/// The value of a default-device property.
fn json(name: &str) -> String {
    format!("{{ \"name\": \"{name}\" }}")
}

impl MockDaemon {
    /// A stereo sink `speakers` with monitors, the default, and a mono source `mic`.
    pub(crate) fn new() -> Self {
        let daemon = MockDaemon(Arc::new(Mutex::new(State {
            down: None,
            refuse_nodes: false,
            lose_links: false,
            fixed: None,
            globals: Vec::new(),
            default: None,
            feeds: Vec::new(),
            nodes: Vec::new(),
            next_id: 30,
        })));
        daemon.add_device("speakers", Class::Sink, 2);
        daemon.add_device("mic", Class::Source, 1);
        daemon.set_default(Some("speakers"));
        daemon
    }

    pub(crate) fn edit<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        f(&mut lock(&self.0))
    }

    fn add(state: &mut State, make: impl FnOnce(u32) -> Global) -> u32 {
        let id = state.next_id;
        state.next_id += 1;
        let global = make(id);
        state.globals.push((id, global.clone()));
        state.feeds.iter().for_each(|f| f.added(global.clone()));
        id
    }

    fn remove(state: &mut State, gone: impl Fn(&Global) -> bool) {
        let removed: Vec<u32> = state
            .globals
            .iter()
            .filter(|g| gone(&g.1))
            .map(|g| g.0)
            .collect();
        state.globals.retain(|g| !removed.contains(&g.0));
        for id in removed {
            state.feeds.iter().for_each(|f| f.removed(id));
        }
    }

    fn add_port(state: &mut State, node: u32, index: u32, name: &str, input: bool, monitor: bool) {
        Self::add(state, |id| {
            Global::Port(Port {
                id,
                node,
                index,
                name: name.to_owned(),
                label: name.rsplit('_').next().unwrap().to_owned(),
                input,
                monitor,
            })
        });
    }

    pub(crate) fn add_device(&self, name: &str, class: Class, channels: u32) {
        self.edit(|s| {
            let node = Self::add(s, |id| {
                Global::Node(Node {
                    id,
                    name: name.to_owned(),
                    label: format!("The {name}"),
                    class,
                })
            });
            for c in 0..channels {
                if class == Class::Sink {
                    Self::add_port(s, node, c, &format!("playback_{}", c + 1), true, false);
                    Self::add_port(s, node, c, &format!("monitor_{}", c + 1), false, true);
                } else {
                    Self::add_port(s, node, c, &format!("capture_{}", c + 1), false, false);
                }
            }
        });
    }

    pub(crate) fn remove_device(&self, name: &str) {
        self.edit(|s| {
            let is_it = |g: &(u32, Global)| matches!(&g.1, Global::Node(n) if n.name == name);
            let node = s.globals.iter().find(|g| is_it(g)).unwrap().0;
            Self::remove(s, |g| match g {
                Global::Node(n) => n.id == node,
                Global::Port(p) => p.node == node,
                _ => false,
            });
        });
    }

    pub(crate) fn set_default(&self, name: Option<&str>) {
        self.edit(|s| {
            s.default = name.map(json);
            let key = Some("default.audio.sink");
            for f in &s.feeds {
                f.metadata("default", key, s.default.as_deref());
            }
        });
    }

    /// Ends every connection; later ones fail until `down` is cleared.
    pub(crate) fn shut_down(&self) {
        self.edit(|s| {
            s.down = Some(PipeWireError::DaemonNotRunning);
            s.feeds.drain(..).for_each(|f| f.disconnected());
        });
    }

    /// The events and request of the node that is open now, for driving its cycles.
    pub(crate) fn node(&self) -> Option<(NodeSpec, NodeEvents)> {
        self.edit(|s| s.nodes.last().map(|n| (n.spec.clone(), n.events.clone())))
    }

    /// The links as `(output port, input port)` names, each with its node's id left out.
    pub(crate) fn links(&self) -> Vec<(String, String)> {
        self.edit(|s| {
            let name = |port: u32| {
                let found = s.globals.iter().find_map(|g| match &g.1 {
                    Global::Port(p) if p.id == port => Some(p.name.clone()),
                    _ => None,
                });
                found.unwrap_or_default()
            };
            let links = s.globals.iter().filter_map(|g| match g.1 {
                Global::Link { output, input, .. } => Some((name(output), name(input))),
                _ => None,
            });
            links.collect()
        })
    }
}

impl PwCore for MockDaemon {
    fn connect(&self, feed: Arc<Feed>) -> Result<Arc<dyn PwConnection>, PipeWireError> {
        let mut state = lock(&self.0);
        if let Some(e) = &state.down {
            return Err(e.clone());
        }
        for (_, global) in &state.globals {
            feed.added(global.clone());
        }
        let set = |key: &str, value: &str| feed.metadata("settings", Some(key), Some(value));
        set("clock.rate", "48000");
        set("clock.allowed-rates", "[ 44100, 48000 ]");
        set("clock.quantum", "1024");
        set("clock.min-quantum", "32");
        set("clock.max-quantum", "2048");
        let key = Some("default.audio.sink");
        feed.metadata("default", key, state.default.as_deref());
        state.feeds.push(feed);
        Ok(Arc::new(self.clone()))
    }
}

impl PwConnection for MockDaemon {
    fn open_node(
        self: Arc<Self>,
        spec: &NodeSpec,
        events: NodeEvents,
    ) -> Result<Box<dyn PwNode>, PipeWireError> {
        let mut state = lock(&self.0);
        if state.refuse_nodes {
            return Err(PipeWireError::NodeRefused);
        }
        // Our nodes are not devices, so the backend sees only their ports.
        let id = state.next_id;
        state.next_id += 1;
        for (input, names) in [(true, &spec.inputs), (false, &spec.outputs)] {
            for (i, name) in (0..).zip(names) {
                Self::add_port(&mut state, id, i, name, input, false);
            }
        }
        let (rate, frames) = state.fixed.unwrap_or((spec.rate, spec.frames));
        state.nodes.push(OwnNode {
            id,
            spec: spec.clone(),
            events: events.clone(),
        });
        drop(state);
        // The cycles in which the graph settles.
        let clock = Clock {
            rate,
            frames,
            ..Clock::default()
        };
        let mut io = MockIo {
            frames: 0,
            inputs: &[],
            outputs: &mut [],
        };
        (0..40).for_each(|_| no_alloc(|| events.process(clock, &mut io)));
        Ok(Box::new(MockNode {
            daemon: (*self).clone(),
            id,
        }))
    }
}

struct MockNode {
    daemon: MockDaemon,
    id: u32,
}

impl PwNode for MockNode {
    fn id(&self) -> Option<u32> {
        Some(self.id)
    }

    fn link(&mut self, ((_, output), (_, input)): Link) -> Result<(), PipeWireError> {
        self.daemon.edit(|s| {
            if !s.lose_links {
                MockDaemon::add(s, |id| Global::Link { id, output, input });
            }
        });
        Ok(())
    }
}

impl Drop for MockNode {
    fn drop(&mut self) {
        self.daemon.edit(|s| {
            s.nodes.retain(|n| n.id != self.id);
            let own = |g: &Global| matches!(g, Global::Port(p) if p.node == self.id);
            // Every link in these tests has one end at our node.
            MockDaemon::remove(s, |g| own(g) || matches!(g, Global::Link { .. }));
        });
    }
}

/// One cycle's buffers: one slice of `frames` samples per port, planar.
pub(crate) struct MockIo<'a> {
    pub(crate) frames: usize,
    pub(crate) inputs: &'a [f32],
    pub(crate) outputs: &'a mut [f32],
}

impl PortIo for MockIo<'_> {
    fn read(&self, port: usize, offset: usize, dst: &mut [f32]) {
        let start = port * self.frames + offset;
        dst.copy_from_slice(&self.inputs[start..start + dst.len()]);
    }
    fn write(&mut self, port: usize, offset: usize, src: &[f32]) {
        let start = port * self.frames + offset;
        self.outputs[start..start + src.len()].copy_from_slice(src);
    }
    fn silence(&mut self) {
        self.outputs.fill(0.0);
    }
}
