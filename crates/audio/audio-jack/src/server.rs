//! The seam between device logic and libjack: `sys` implements it with the real library on
//! Linux and `mock` with an in-memory server for tests on every OS.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::{JackError, JackPort, PortDirection};

/// Locks `m`. Nothing guarded in this crate is left half-changed by a panic.
pub(crate) fn lock<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A client's own port buffers during one process cycle. Every method is real-time safe.
pub(crate) trait PortIo {
    /// Copies input port `port` (in registration order), from frame `offset`, into `dst`.
    fn read(&self, port: usize, offset: usize, dst: &mut [f32]);
    /// Copies `src` to output port `port` (in registration order), from frame `offset`.
    fn write(&mut self, port: usize, offset: usize, src: &[f32]);
    /// Zeroes every output port for the whole cycle.
    fn silence(&mut self);
}

/// What a server tells a client.
///
/// `process` runs on the client's audio thread. The rest run on JACK's own threads, which may
/// not call back into JACK, allocate or lock: implementations only touch atomics.
pub(crate) trait ClientEvents: Send + Sync {
    fn process(&self, frames: usize, io: &mut dyn PortIo) {
        let _ = frames;
        io.silence();
    }
    fn xrun(&self) {}
    /// A client or a port appeared or disappeared.
    fn graph_changed(&self) {}
    fn shutdown(&self);
}

/// One client of a server. Dropping it leaves the server; no event arrives after that.
pub(crate) trait JackClient: Send {
    /// The name the server gave the client, which may differ from the one asked for.
    fn name(&self) -> &str;
    fn sample_rate(&self) -> u32;
    fn buffer_size(&self) -> u32;
    /// Every audio port on the server, in the server's order.
    fn ports(&self) -> Vec<JackPort>;
    /// Registers a port of this client. Only before `activate`.
    fn register(&mut self, name: &str, direction: PortDirection) -> Result<(), JackError>;
    /// Starts `ClientEvents::process`.
    fn activate(&mut self) -> Result<(), JackError>;
    fn connect(&self, source: &str, destination: &str) -> Result<(), JackError>;
    fn disconnect(&self, source: &str, destination: &str) -> Result<(), JackError>;
    /// The longest latency of this client's ports of `direction`, in frames, as the graph
    /// reports it: capture latency for inputs, playback latency for outputs.
    fn latency(&self, direction: PortDirection) -> u32;
}

/// Opens clients on a server.
pub(crate) trait JackServer: Send + Sync {
    fn open_client(
        &self,
        name: &str,
        events: Arc<dyn ClientEvents>,
    ) -> Result<Box<dyn JackClient>, JackError>;
}

/// The server on platforms where this backend has none.
#[cfg(not(target_os = "linux"))]
pub(crate) struct NoServer;

#[cfg(not(target_os = "linux"))]
impl JackServer for NoServer {
    fn open_client(
        &self,
        _name: &str,
        _events: Arc<dyn ClientEvents>,
    ) -> Result<Box<dyn JackClient>, JackError> {
        Err(JackError::Unavailable)
    }
}
