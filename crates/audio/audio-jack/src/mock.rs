//! An in-memory JACK server for tests: the test plays the audio thread and the hardware.

use std::sync::{Arc, Mutex};

use syrp_rt::no_alloc;

use crate::server::{ClientEvents, JackClient, JackServer, PortIo, lock};
use crate::{JackError, JackPort, PortDirection};

struct MockClientState {
    name: String,
    events: Arc<dyn ClientEvents>,
    active: bool,
}

pub(crate) struct State {
    /// The error `open_client` returns, if any.
    pub(crate) down: Option<JackError>,
    pub(crate) rate: u32,
    pub(crate) size: u32,
    pub(crate) ports: Vec<JackPort>,
    pub(crate) connections: Vec<(String, String)>,
    /// Ports that refuse connections.
    pub(crate) refuse: Option<String>,
    pub(crate) latency: (u32, u32),
    clients: Vec<MockClientState>,
}

#[derive(Clone)]
pub(crate) struct MockServer(Arc<Mutex<State>>);

impl MockServer {
    /// 48 kHz, 64 frames, with a sound card `system` (2 in, 2 out) and a mono player `synth`.
    pub(crate) fn new() -> Self {
        let port = |name: &str, d, physical| JackPort::new(name.to_owned(), d, physical);
        MockServer(Arc::new(Mutex::new(State {
            down: None,
            rate: 48_000,
            size: 64,
            ports: vec![
                port("synth:out", PortDirection::Output, false),
                port("system:capture_1", PortDirection::Output, true),
                port("system:capture_2", PortDirection::Output, true),
                port("system:playback_1", PortDirection::Input, true),
                port("system:playback_2", PortDirection::Input, true),
            ],
            connections: Vec::new(),
            refuse: None,
            latency: (0, 0),
            clients: Vec::new(),
        })))
    }

    pub(crate) fn edit<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        f(&mut lock(&self.0))
    }

    /// The events of active client `name`, for driving its callbacks.
    pub(crate) fn events(&self, name: &str) -> Option<Arc<dyn ClientEvents>> {
        let state = lock(&self.0);
        let client = state.clients.iter().find(|c| c.name == name && c.active)?;
        Some(client.events.clone())
    }

    pub(crate) fn client_names(&self) -> Vec<String> {
        lock(&self.0)
            .clients
            .iter()
            .map(|c| c.name.clone())
            .collect()
    }

    /// Changes the ports, then tells every client.
    pub(crate) fn change_ports(&self, f: impl FnOnce(&mut Vec<JackPort>)) {
        let events: Vec<_> = self.edit(|s| {
            f(&mut s.ports);
            s.clients.iter().map(|c| c.events.clone()).collect()
        });
        events.iter().for_each(|e| no_alloc(|| e.graph_changed()));
    }

    /// Stops the server: later opens fail and every client is told.
    pub(crate) fn shut_down(&self) {
        let events: Vec<_> = self.edit(|s| {
            s.down = Some(JackError::ServerNotRunning);
            s.clients.iter().map(|c| c.events.clone()).collect()
        });
        events.iter().for_each(|e| no_alloc(|| e.shutdown()));
    }
}

impl JackServer for MockServer {
    fn open_client(
        &self,
        name: &str,
        events: Arc<dyn ClientEvents>,
    ) -> Result<Box<dyn JackClient>, JackError> {
        let mut state = lock(&self.0);
        if let Some(e) = &state.down {
            return Err(e.clone());
        }
        let taken = |n: &str| state.clients.iter().any(|c| c.name == n);
        let mut unique = name.to_owned();
        let mut suffix = 0;
        while taken(&unique) {
            suffix += 1;
            unique = format!("{name}-{suffix:02}");
        }
        state.clients.push(MockClientState {
            name: unique.clone(),
            events,
            active: false,
        });
        Ok(Box::new(MockClient {
            server: self.clone(),
            name: unique,
        }))
    }
}

struct MockClient {
    server: MockServer,
    name: String,
}

impl Drop for MockClient {
    fn drop(&mut self) {
        let prefix = format!("{}:", self.name);
        self.server.edit(|s| {
            s.clients.retain(|c| c.name != self.name);
            s.ports.retain(|p| !p.name().starts_with(&prefix));
            s.connections
                .retain(|(a, b)| !a.starts_with(&prefix) && !b.starts_with(&prefix));
        });
    }
}

impl JackClient for MockClient {
    fn name(&self) -> &str {
        &self.name
    }
    fn sample_rate(&self) -> u32 {
        self.server.edit(|s| s.rate)
    }
    fn buffer_size(&self) -> u32 {
        self.server.edit(|s| s.size)
    }
    fn ports(&self) -> Vec<JackPort> {
        self.server.edit(|s| s.ports.clone())
    }
    fn register(&mut self, name: &str, direction: PortDirection) -> Result<(), JackError> {
        let name = format!("{}:{name}", self.name);
        self.server.edit(|s| {
            s.ports.push(JackPort::new(name, direction, false));
        });
        Ok(())
    }
    fn activate(&mut self) -> Result<(), JackError> {
        self.server.edit(|s| {
            for c in s.clients.iter_mut().filter(|c| c.name == self.name) {
                c.active = true;
            }
        });
        Ok(())
    }
    fn connect(&self, source: &str, destination: &str) -> Result<(), JackError> {
        let pair = (source.to_owned(), destination.to_owned());
        self.server.edit(|s| {
            let has = |n: &str, d| s.ports.iter().any(|p| p.name() == n && p.direction() == d);
            let ok = has(source, PortDirection::Output)
                && has(destination, PortDirection::Input)
                && s.refuse.as_deref() != Some(destination);
            if !ok {
                let (source, destination) = pair;
                return Err(JackError::Connection {
                    source,
                    destination,
                });
            }
            s.connections.push(pair);
            Ok(())
        })
    }
    fn disconnect(&self, source: &str, destination: &str) -> Result<(), JackError> {
        let pair = (source.to_owned(), destination.to_owned());
        self.server.edit(|s| {
            let found = s.connections.iter().position(|c| *c == pair);
            let (source, destination) = pair;
            let e = JackError::Connection {
                source,
                destination,
            };
            s.connections.remove(found.ok_or(e)?);
            Ok(())
        })
    }
    fn latency(&self, direction: PortDirection) -> u32 {
        let (capture, playback) = self.server.edit(|s| s.latency);
        match direction {
            PortDirection::Input => capture,
            PortDirection::Output => playback,
        }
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
