//! The seam between device logic and libpipewire: `sys` implements it with the real library on
//! Linux and `mock` with an in-memory daemon for tests on every OS.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::Thread;

use crate::PipeWireError;
use crate::engine::Engine;
use crate::graph::Feed;

/// Locks `m`. Nothing guarded in this crate is left half-changed by a panic.
pub(crate) fn lock<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The monitor thread's mailbox: flags and a wake-up, usable from PipeWire's threads.
#[derive(Default)]
pub(crate) struct Signal {
    flags: AtomicU8,
    thread: OnceLock<Thread>,
}

impl Signal {
    /// A device lost its node or its rate.
    pub(crate) const LOST: u8 = 1;
    pub(crate) const QUIT: u8 = 2;
    /// The graph changed.
    pub(crate) const CHANGED: u8 = 4;

    /// Raises `flag` and wakes the monitor. No allocation and no lock.
    pub(crate) fn raise(&self, flag: u8) {
        self.flags.fetch_or(flag, Ordering::AcqRel);
        if let Some(t) = self.thread.get() {
            t.unpark();
        }
    }

    /// Makes the calling thread the one `raise` wakes. Call it before the first `take`.
    pub(crate) fn attach(&self) {
        let _ = self.thread.set(std::thread::current());
    }

    /// The flags raised since the last call.
    pub(crate) fn take(&self) -> u8 {
        self.flags.swap(0, Ordering::AcqRel)
    }
}

/// A node's own port buffers during one process cycle. Every method is real-time safe.
pub(crate) trait PortIo {
    /// Copies input port `port` (in `NodeSpec` order), from frame `offset`, into `dst`.
    fn read(&self, port: usize, offset: usize, dst: &mut [f32]);
    /// Copies `src` to output port `port` (in `NodeSpec` order), from frame `offset`.
    fn write(&mut self, port: usize, offset: usize, src: &[f32]);
    /// Zeroes every output port for the whole cycle.
    fn silence(&mut self);
}

/// The driver's clock during one cycle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Clock {
    pub(crate) rate: u32,
    pub(crate) frames: u32,
    /// Frames between the graph and the hardware; negative for playback.
    pub(crate) delay: i64,
    /// The total time lost to xruns so far.
    pub(crate) xrun: u64,
}

/// What PipeWire tells a node: `process` on the data thread, `failed` on any thread.
#[derive(Clone)]
pub(crate) struct NodeEvents {
    pub(crate) engine: Arc<Engine>,
    pub(crate) signal: Arc<Signal>,
}

impl NodeEvents {
    /// Runs one cycle. Real-time safe.
    pub(crate) fn process(&self, clock: Clock, io: &mut dyn PortIo) {
        if !self.engine.process(clock, io) {
            self.failed();
        }
    }

    /// The node cannot run any more.
    pub(crate) fn failed(&self) {
        self.engine.set_lost();
        self.signal.raise(Signal::LOST);
    }
}

/// The node an open device creates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NodeSpec {
    pub(crate) name: String,
    pub(crate) rate: u32,
    pub(crate) frames: u32,
    /// Names of the ports that receive audio.
    pub(crate) inputs: Vec<String>,
    /// Names of the ports that send audio.
    pub(crate) outputs: Vec<String>,
}

/// The two ends of a link as `(node id, port id)`; audio flows from the first to the second.
pub(crate) type Link = ((u32, u32), (u32, u32));

/// A node of ours. Dropping it removes it and its links; no cycle runs after that.
pub(crate) trait PwNode: Send {
    /// The node's id in the registry, once the daemon has given it one.
    fn id(&self) -> Option<u32>;
    /// Asks for a link that lives as long as the node. The registry shows when it exists.
    fn link(&mut self, link: Link) -> Result<(), PipeWireError>;
}

/// A connection to a daemon. Nodes keep theirs alive.
pub(crate) trait PwConnection: Send + Sync {
    fn open_node(
        self: Arc<Self>,
        spec: &NodeSpec,
        events: NodeEvents,
    ) -> Result<Box<dyn PwNode>, PipeWireError>;
}

/// Connects to a daemon.
pub(crate) trait PwCore: Send + Sync {
    /// Returns once `feed` has every object and property that existed at the start.
    fn connect(&self, feed: Arc<Feed>) -> Result<Arc<dyn PwConnection>, PipeWireError>;
}

/// The daemon on platforms where this backend has none.
#[cfg(not(target_os = "linux"))]
pub(crate) struct NoCore;

#[cfg(not(target_os = "linux"))]
impl PwCore for NoCore {
    fn connect(&self, _feed: Arc<Feed>) -> Result<Arc<dyn PwConnection>, PipeWireError> {
        Err(PipeWireError::Unavailable)
    }
}
