// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The backend's logic over one sequencer client, independent of alsa-lib.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::ThreadId;
use std::time::Duration;

use syrp_device_api::{
    DeviceChange, DeviceChangeNotifier, DeviceError, DeviceId, DeviceInfo, MidiInput,
    MidiInputCallback, MidiOutput,
};
use syrp_midi::{MidiData, MidiMessage};
use syrp_thread::{current_thread_id, sleep};

use crate::AlsaMidiError;
use crate::event::{Addr, Decoder, Received, SeqEvent, encode, kind};
use crate::ports::{Direction, PortDesc, Registry, caps, device_id, display_name};

// Linux error numbers, spelled out so that this module also builds on other systems.
pub(crate) const EINTR: i32 = 4;
pub(crate) const EAGAIN: i32 = 11;
pub(crate) const ENOMEM: i32 = 12;
pub(crate) const ENOSPC: i32 = 28;

/// The system client's port that announces clients and ports coming and going.
pub(crate) const ANNOUNCE: Addr = Addr { client: 0, port: 1 };

/// How long a full receiver may accept nothing before a send gives up.
const STALL_LIMIT: Duration = Duration::from_secs(2);
const RETRY_WAIT: Duration = Duration::from_millis(2);

/// A long SysEx is paced: after this many events of it, the sender sleeps for a moment. Receivers
/// have small event pools and lose everything in them when they overflow.
const PACE_EVENTS: usize = 4;
const PACE_WAIT: Duration = Duration::from_millis(1);

/// What the backend needs from a sequencer client. Errors are negative error numbers.
pub(crate) trait Seq: Send + 'static {
    /// Every port of every other client but the system client.
    fn ports(&mut self) -> Result<Vec<PortDesc>, i32>;
    /// Creates a port of this client and returns its number.
    fn create_port(&mut self, name: &str, caps: u32) -> Result<u8, i32>;
    fn delete_port(&mut self, port: u8);
    /// Makes the local `port` receive everything `from` sends.
    fn connect_from(&mut self, port: u8, from: Addr) -> Result<(), i32>;
    /// Makes `to` receive everything the local `port` sends.
    fn connect_to(&mut self, port: u8, to: Addr) -> Result<(), i32>;
    /// The next received event, or `None` if there is none now. `-ENOSPC` says that events
    /// were lost.
    fn read(&mut self) -> Result<Option<Received>, i32>;
    /// Sends an event from the local `port` to its subscribers, at once.
    fn send(&mut self, port: u8, event: &SeqEvent<&[u8]>) -> Result<(), i32>;
    /// How many ports receive what the local `port` sends.
    fn subscribers(&mut self, port: u8) -> usize;
}

pub(crate) fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The receiving end of an open input.
struct Sink {
    started: AtomicBool,
    /// The device's port has gone.
    gone: AtomicBool,
    /// Held while the callback runs.
    receiver: Mutex<(Decoder, Box<dyn MidiInputCallback>)>,
}

/// An open port of this client.
struct OpenPort {
    port: u8,
    /// The device's port, or `None` for a virtual port.
    device: Option<Addr>,
    end: End,
}

enum End {
    Input(Arc<Sink>),
    Output(Arc<AtomicBool>),
}

impl End {
    fn mark_gone(&self) {
        match self {
            End::Input(sink) => sink.gone.store(true, Ordering::Release),
            End::Output(gone) => gone.store(true, Ordering::Release),
        }
    }
}

struct State<S> {
    seq: S,
    registry: Registry,
    open: Vec<OpenPort>,
}

impl<S: Seq> State<S> {
    /// Brings the registry up to date. If the ports cannot be listed, it stays as it is.
    fn refresh(&mut self) -> Vec<DeviceChange> {
        let Ok(ports) = self.seq.ports() else {
            return Vec::new();
        };
        let result = self.registry.update(ports);
        self.settle(result)
    }

    /// Marks the open ports of devices that have gone.
    fn settle(&mut self, (gone, changes): (Vec<Addr>, Vec<DeviceChange>)) -> Vec<DeviceChange> {
        for open in &self.open {
            if open.device.is_some_and(|d| gone.contains(&d)) {
                open.end.mark_gone();
            }
        }
        changes
    }
}

/// One sequencer client, shared by the device type, its open ports and the receive thread.
///
/// alsa-lib does not promise that one handle may be used from several threads, so `state` is
/// locked around every call. It is never held while a callback or a notifier runs.
pub(crate) struct Backend<S> {
    client_name: String,
    announce_port: u8,
    state: Mutex<State<S>>,
    notifier: Mutex<Option<DeviceChangeNotifier>>,
    receive_thread: OnceLock<ThreadId>,
}

impl<S: Seq> Backend<S> {
    /// Subscribes to announcements and takes the first list of ports.
    pub(crate) fn new(mut seq: S, client_name: String) -> Result<Self, AlsaMidiError> {
        let announce_port = seq
            .create_port("Announcements", caps::WRITE | caps::NO_EXPORT)
            .map_err(|errno| AlsaMidiError::PortCreate { errno })?;
        seq.connect_from(announce_port, ANNOUNCE)
            .map_err(|errno| AlsaMidiError::Connect { errno })?;
        let mut state = State {
            seq,
            registry: Registry::default(),
            open: Vec::new(),
        };
        state.refresh();
        Ok(Backend {
            client_name,
            announce_port,
            state: Mutex::new(state),
            notifier: Mutex::new(None),
            receive_thread: OnceLock::new(),
        })
    }

    /// Runs `f` on the sequencer client.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn with_seq<R>(&self, f: impl FnOnce(&mut S) -> R) -> R {
        f(&mut lock(&self.state).seq)
    }

    pub(crate) fn set_notifier(&self, notifier: Option<DeviceChangeNotifier>) {
        *lock(&self.notifier) = notifier;
    }

    fn notify(&self, changes: Vec<DeviceChange>) {
        let notifier = lock(&self.notifier).clone();
        if let Some(notifier) = notifier {
            changes.into_iter().for_each(|c| notifier.notify(c));
        }
    }

    pub(crate) fn devices(&self, direction: Direction) -> Vec<DeviceInfo> {
        let mut state = lock(&self.state);
        let changes = state.refresh();
        let list = state.registry.list(direction);
        drop(state);
        self.notify(changes);
        list
    }

    /// Handles everything received so far. Called by the receive thread, with `now` giving the
    /// time in seconds. Returns how many events there were, or the error that ends reception.
    pub(crate) fn pump(&self, now: impl Fn() -> f64) -> Result<usize, i32> {
        self.receive_thread.get_or_init(current_thread_id);
        for count in 0.. {
            let mut state = lock(&self.state);
            let received = match state.seq.read() {
                Ok(Some(received)) => received,
                Ok(None) => return Ok(count),
                Err(errno) if errno == -ENOSPC || errno == -EINTR => {
                    // Announcements and parts of a SysEx may be among the lost events.
                    let changes = state.refresh();
                    let sinks: Vec<_> = state.open.iter().filter_map(OpenPort::sink).collect();
                    drop(state);
                    sinks.iter().for_each(|s| lock(&s.receiver).0.reset());
                    self.notify(changes);
                    continue;
                }
                Err(errno) => {
                    state.open.iter().for_each(|open| open.end.mark_gone());
                    return Err(errno);
                }
            };
            if received.port == self.announce_port {
                let changes = announcement(&mut state, &received.event);
                drop(state);
                self.notify(changes);
                continue;
            }
            let open = state.open.iter().find(|open| open.port == received.port);
            let sink = open.and_then(OpenPort::sink);
            drop(state);
            if let Some(sink) = sink {
                sink.receive(&received, now());
            }
        }
        Ok(0)
    }

    /// Creates a port and connects it to `device`, if there is one.
    fn open_port(
        &self,
        state: &mut State<S>,
        name: &str,
        caps: u32,
        device: Option<Addr>,
        end: End,
    ) -> Result<u8, AlsaMidiError> {
        let port = state
            .seq
            .create_port(name, caps)
            .map_err(|errno| AlsaMidiError::PortCreate { errno })?;
        let connected = match (device, &end) {
            (None, _) => Ok(()),
            (Some(from), End::Input(_)) => state.seq.connect_from(port, from),
            (Some(to), End::Output(_)) => state.seq.connect_to(port, to),
        };
        if let Err(errno) = connected {
            state.seq.delete_port(port);
            return Err(AlsaMidiError::Connect { errno });
        }
        state.open.push(OpenPort { port, device, end });
        Ok(port)
    }

    /// Finds the device `id`, after a look at which ports there are now.
    fn find<'a>(
        &'a self,
        id: &DeviceId,
        direction: Direction,
    ) -> Result<(MutexGuard<'a, State<S>>, Addr, DeviceInfo), DeviceError> {
        let mut state = lock(&self.state);
        let changes = state.refresh();
        let found = state.registry.find(id, direction);
        // The notifier only posts to another thread, so it may run under the lock.
        self.notify(changes);
        let (addr, info) = found.ok_or(DeviceError::NotFound)?;
        Ok((state, addr, info))
    }

    fn close_port(&self, port: u8) {
        let mut state = lock(&self.state);
        state.open.retain(|open| open.port != port);
        state.seq.delete_port(port);
    }

    /// The info other programs see for a virtual port, if no other port has the same names.
    fn virtual_info(&self, name: &str) -> DeviceInfo {
        DeviceInfo::new(
            device_id(&self.client_name, name, 1),
            display_name(&self.client_name, name),
        )
    }

    fn send(&self, port: u8, message: &MidiMessage) -> Result<(), AlsaMidiError> {
        let mut sent = 0;
        encode(message.bytes(), |event| {
            if sent > 0 && sent % PACE_EVENTS == 0 {
                sleep(PACE_WAIT);
            }
            sent += 1;
            send_when_free(|| {
                let mut state = lock(&self.state);
                let sent = state.seq.send(port, &event);
                sent.map_err(|errno| (errno, state.seq.subscribers(port) <= 1))
            })
        })
    }
}

/// Calls `send` until it succeeds, as long as the receiver is only full. An error comes with
/// whether trying again is safe: with several receivers it would repeat data for some.
pub(crate) fn send_when_free(
    mut send: impl FnMut() -> Result<(), (i32, bool)>,
) -> Result<(), AlsaMidiError> {
    let mut waited = Duration::ZERO;
    while let Err((errno, may_retry)) = send() {
        let full = [EAGAIN, ENOMEM, ENOSPC].contains(&errno.wrapping_neg());
        if !full || !may_retry || waited >= STALL_LIMIT {
            return Err(AlsaMidiError::Send { errno });
        }
        sleep(RETRY_WAIT);
        waited += RETRY_WAIT;
    }
    Ok(())
}

impl OpenPort {
    fn sink(&self) -> Option<Arc<Sink>> {
        match &self.end {
            End::Input(sink) => Some(Arc::clone(sink)),
            End::Output(_) => None,
        }
    }
}

/// Follows an event from the system's announce port.
fn announcement<S: Seq>(state: &mut State<S>, event: &SeqEvent<Vec<u8>>) -> Vec<DeviceChange> {
    let [client, port, ..] = event.data;
    let removed = match event.kind {
        kind::PORT_EXIT => state.registry.remove(|p| p.addr == Addr { client, port }),
        kind::CLIENT_EXIT => state.registry.remove(|p| p.addr.client == client),
        kind::CLIENT_START | kind::CLIENT_CHANGE | kind::PORT_START | kind::PORT_CHANGE => {
            Default::default()
        }
        _ => return Vec::new(),
    };
    let mut changes = state.settle(removed);
    changes.extend(state.refresh());
    changes
}

impl Sink {
    fn new(callback: Box<dyn MidiInputCallback>) -> Arc<Self> {
        Arc::new(Sink {
            started: AtomicBool::new(false),
            gone: AtomicBool::new(false),
            receiver: Mutex::new((Decoder::default(), callback)),
        })
    }

    fn receive(&self, received: &Received, time: f64) {
        let mut receiver = lock(&self.receiver);
        let (decoder, callback) = &mut *receiver;
        if !self.started.load(Ordering::Acquire) {
            return;
        }
        // A panicking callback must not end reception for every other port.
        let result = catch_unwind(AssertUnwindSafe(|| {
            decoder.feed(received.source, &received.event, time, |m| {
                // The callback may have stopped its own input.
                if self.started.load(Ordering::Acquire) {
                    callback.message(m);
                }
            })
        }));
        // The decoder has dropped any bad event; the contract has nowhere to report it.
        if result.is_err() {
            self.started.store(false, Ordering::Release);
        }
    }
}

/// An open input. `K` keeps the receive thread running.
struct Input<S: Seq, K> {
    backend: Arc<Backend<S>>,
    info: DeviceInfo,
    port: u8,
    sink: Arc<Sink>,
    _keep: K,
}

impl<S: Seq, K: Send> MidiInput for Input<S, K> {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn start(&mut self) -> Result<(), DeviceError> {
        if self.sink.gone.load(Ordering::Acquire) {
            return Err(DeviceError::Disconnected);
        }
        self.sink.started.store(true, Ordering::Release);
        Ok(())
    }

    fn stop(&mut self) {
        self.sink.started.store(false, Ordering::Release);
        // Wait for a running callback, unless this is that callback.
        if self.backend.receive_thread.get() != Some(&current_thread_id()) {
            lock(&self.sink.receiver).0.reset();
        }
    }
}

impl<S: Seq, K> Drop for Input<S, K> {
    fn drop(&mut self) {
        self.sink.started.store(false, Ordering::Release);
        self.backend.close_port(self.port);
        if self.backend.receive_thread.get() != Some(&current_thread_id()) {
            drop(lock(&self.sink.receiver));
        }
    }
}

struct Output<S: Seq, K> {
    backend: Arc<Backend<S>>,
    info: DeviceInfo,
    port: u8,
    gone: Arc<AtomicBool>,
    _keep: K,
}

impl<S: Seq, K: Send> MidiOutput for Output<S, K> {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn send(&mut self, message: &MidiMessage) -> Result<(), DeviceError> {
        if self.gone.load(Ordering::Acquire) {
            return Err(DeviceError::Disconnected);
        }
        Ok(self.backend.send(self.port, message)?)
    }
}

impl<S: Seq, K> Drop for Output<S, K> {
    fn drop(&mut self) {
        self.backend.close_port(self.port);
    }
}

/// Opens the input device `id`; `keep` lives as long as the input.
pub(crate) fn open_input<S: Seq, K: Send + 'static>(
    backend: &Arc<Backend<S>>,
    keep: K,
    id: &DeviceId,
    callback: Box<dyn MidiInputCallback>,
) -> Result<Box<dyn MidiInput>, DeviceError> {
    let (mut state, addr, info) = backend.find(id, Direction::Input)?;
    let sink = Sink::new(callback);
    let caps = caps::WRITE | caps::NO_EXPORT;
    let end = End::Input(Arc::clone(&sink));
    let port = backend.open_port(&mut state, info.name(), caps, Some(addr), end)?;
    drop(state);
    Ok(input(backend, keep, info, port, sink))
}

/// Opens the output device `id`.
pub(crate) fn open_output<S: Seq, K: Send + 'static>(
    backend: &Arc<Backend<S>>,
    keep: K,
    id: &DeviceId,
) -> Result<Box<dyn MidiOutput>, DeviceError> {
    let (mut state, addr, info) = backend.find(id, Direction::Output)?;
    let gone = Arc::new(AtomicBool::new(false));
    let caps = caps::READ | caps::NO_EXPORT;
    let end = End::Output(Arc::clone(&gone));
    let port = backend.open_port(&mut state, info.name(), caps, Some(addr), end)?;
    drop(state);
    Ok(output(backend, keep, info, port, gone))
}

/// Creates a port that other programs send to.
pub(crate) fn virtual_input<S: Seq, K: Send + 'static>(
    backend: &Arc<Backend<S>>,
    keep: K,
    name: &str,
    callback: Box<dyn MidiInputCallback>,
) -> Result<Box<dyn MidiInput>, AlsaMidiError> {
    let sink = Sink::new(callback);
    let caps = caps::WRITE | caps::SUBS_WRITE;
    let end = End::Input(Arc::clone(&sink));
    let port = backend.open_port(&mut lock(&backend.state), name, caps, None, end)?;
    Ok(input(backend, keep, backend.virtual_info(name), port, sink))
}

/// Creates a port that other programs receive from.
pub(crate) fn virtual_output<S: Seq, K: Send + 'static>(
    backend: &Arc<Backend<S>>,
    keep: K,
    name: &str,
) -> Result<Box<dyn MidiOutput>, AlsaMidiError> {
    let gone = Arc::new(AtomicBool::new(false));
    let caps = caps::READ | caps::SUBS_READ;
    let end = End::Output(Arc::clone(&gone));
    let port = backend.open_port(&mut lock(&backend.state), name, caps, None, end)?;
    Ok(output(
        backend,
        keep,
        backend.virtual_info(name),
        port,
        gone,
    ))
}

fn input<S: Seq, K: Send + 'static>(
    backend: &Arc<Backend<S>>,
    keep: K,
    info: DeviceInfo,
    port: u8,
    sink: Arc<Sink>,
) -> Box<dyn MidiInput> {
    Box::new(Input {
        backend: Arc::clone(backend),
        info,
        port,
        sink,
        _keep: keep,
    })
}

fn output<S: Seq, K: Send + 'static>(
    backend: &Arc<Backend<S>>,
    keep: K,
    info: DeviceInfo,
    port: u8,
    gone: Arc<AtomicBool>,
) -> Box<dyn MidiOutput> {
    Box::new(Output {
        backend: Arc::clone(backend),
        info,
        port,
        gone,
        _keep: keep,
    })
}
