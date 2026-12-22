//! The real JACK server, through libjack.
//!
//! libjack 2 keeps process-wide state about one server. When that server has gone, the next
//! `jack_client_open` frees every client the process still has, so a handle kept by another
//! device would dangle. This module therefore keeps all its handles in one table behind one
//! lock, closes them itself once the server is gone and before it opens anything, and never
//! uses a handle that is no longer in the table.

mod api;

use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_ulong, c_void};
use std::ptr::{NonNull, null};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use api::{Api, Client, LatencyRange, RawPort};

use crate::server::{ClientEvents, JackClient, JackServer, PortIo, lock};
use crate::{JackError, JackPort, PortDirection};

const NO_START_SERVER: c_uint = 0x01;
const SERVER_NAME: c_uint = 0x04;
const STATUS_SERVER_FAILED: c_uint = 0x10;
const PORT_IS_INPUT: c_ulong = 0x1;
const PORT_IS_OUTPUT: c_ulong = 0x2;
const PORT_IS_PHYSICAL: c_ulong = 0x4;
const CAPTURE_LATENCY: c_uint = 0;
const PLAYBACK_LATENCY: c_uint = 1;
const AUDIO_TYPE: &CStr = c"32 bit float mono audio";

/// Every client this process has open through this module.
static OPEN: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

struct Entry {
    raw: Client,
    callbacks: Arc<Callbacks>,
    server: Option<String>,
}

// SAFETY: JACK client handles may be used from any thread; the `OPEN` lock serialises the calls.
unsafe impl Send for Entry {}

/// The argument of every callback of one client.
struct Callbacks {
    events: Arc<dyn ClientEvents>,
    /// The server has gone, or the client is being closed.
    ended: AtomicBool,
    /// The process callback is running.
    in_cycle: AtomicBool,
    port_buffer: unsafe extern "C" fn(*mut RawPort, u32) -> *mut c_void,
    /// Set once, by `activate`.
    ports: OnceLock<Ports>,
}

#[derive(Default, Clone)]
struct Ports {
    inputs: Vec<NonNull<RawPort>>,
    outputs: Vec<NonNull<RawPort>>,
}

// SAFETY: a port handle is only an address passed back to libjack, which allows any thread.
unsafe impl Send for Ports {}
// SAFETY: as above; the lists are never changed while shared.
unsafe impl Sync for Ports {}

impl Callbacks {
    fn ports(&self) -> &Ports {
        static NONE: Ports = Ports {
            inputs: Vec::new(),
            outputs: Vec::new(),
        };
        self.ports.get().unwrap_or(&NONE)
    }
}

impl Entry {
    /// Closes the client after its process callback has returned for the last time, because
    /// closing may cancel JACK's audio thread. Returns whether it had not ended before.
    fn close(self, api: &Api) -> bool {
        // SeqCst pairs with `on_process`: either it sees `ended`, or this sees `in_cycle`.
        let was_live = !self.callbacks.ended.swap(true, Ordering::SeqCst);
        while self.callbacks.in_cycle.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_micros(100));
        }
        // SAFETY: the handle came from `jack_client_open`, and taking the entry out of the
        // table means it is closed once. JACK runs no callback after this, and `callbacks`
        // lives until the end of this function at least.
        unsafe { (api.client_close)(self.raw) };
        was_live
    }

    /// Whether the server still answers. Unlike `ended` this notices its death at once.
    fn answers(&self, api: &Api) -> bool {
        let Some(uuid_for_name) = api.uuid_for_name else {
            return true;
        };
        // SAFETY: the client is open, its name is a C string it owns, and the answer is null
        // or a string to be released with `jack_free`.
        unsafe {
            let uuid = uuid_for_name(self.raw, (api.client_name)(self.raw));
            if !uuid.is_null() {
                (api.free)(uuid.cast());
            }
            !uuid.is_null()
        }
    }
}

/// Closes every client if the server has gone, so that libjack does not free them itself.
fn close_if_server_gone(api: &Api, open: &mut Vec<Entry>) {
    let ended = |e: &Entry| e.callbacks.ended.load(Ordering::Acquire);
    if open.iter().any(ended) || open.first().is_some_and(|e| !e.answers(api)) {
        for entry in open.drain(..) {
            let events = Arc::clone(&entry.callbacks.events);
            if entry.close(api) {
                events.shutdown();
            }
        }
    }
}

/// The real server, reached through libjack.
pub(crate) struct LibJack {
    server_name: Option<String>,
}

impl LibJack {
    pub(crate) fn new(server_name: Option<String>) -> Self {
        LibJack { server_name }
    }
}

/// `text` as a C string; text after a NUL cannot reach C and is dropped.
fn c_string(text: &str) -> CString {
    let text = text.split('\0').next().unwrap_or_default();
    CString::new(text).unwrap_or_default()
}

impl JackServer for LibJack {
    fn open_client(
        &self,
        name: &str,
        events: Arc<dyn ClientEvents>,
    ) -> Result<Box<dyn JackClient>, JackError> {
        let api = Api::get().ok_or(JackError::Unavailable)?;
        let mut open = lock(&OPEN);
        close_if_server_gone(api, &mut open);
        if open.iter().any(|e| e.server != self.server_name) {
            return Err(JackError::OtherServerInUse);
        }
        let (name, server) = (c_string(name), self.server_name.as_deref().map(c_string));
        let mut status: c_uint = 0;
        // SAFETY: the strings and `status` outlive the call. JACK reads the optional argument
        // only when the server-name option is set, and then it is a valid C string.
        let raw = unsafe {
            match &server {
                Some(s) => (api.client_open)(
                    name.as_ptr(),
                    NO_START_SERVER | SERVER_NAME,
                    &raw mut status,
                    s.as_ptr(),
                ),
                None => (api.client_open)(name.as_ptr(), NO_START_SERVER, &raw mut status),
            }
        };
        if open
            .iter()
            .any(|e| e.callbacks.ended.load(Ordering::Acquire))
        {
            // The server died during the call, so libjack may have freed these. Their handles
            // must not be used again, and their callbacks may still run: leak both.
            for entry in open.drain(..) {
                entry.callbacks.events.shutdown();
                std::mem::forget(entry.callbacks);
            }
        }
        if raw.is_null() {
            return Err(if status & STATUS_SERVER_FAILED != 0 {
                JackError::ServerNotRunning
            } else {
                JackError::ClientRefused { status }
            });
        }
        let callbacks = Arc::new(Callbacks {
            events,
            ended: AtomicBool::new(false),
            in_cycle: AtomicBool::new(false),
            port_buffer: api.port_buffer,
            ports: OnceLock::new(),
        });
        let arg = Arc::as_ptr(&callbacks).cast_mut().cast::<c_void>();
        // SAFETY: the client is open and not active. JACK returns its name as a C string that
        // lives as long as the client, and it is copied here. `arg` stays valid until the
        // client is closed: the table entry holds the `Arc`, and is dropped after closing.
        let name = unsafe {
            (api.set_xrun)(raw, on_xrun, arg);
            (api.set_port_change)(raw, on_port_change, arg);
            (api.set_client_change)(raw, on_client_change, arg);
            (api.on_shutdown)(raw, on_shutdown, arg);
            CStr::from_ptr((api.client_name)(raw))
                .to_string_lossy()
                .into_owned()
        };
        open.push(Entry {
            raw,
            callbacks: Arc::clone(&callbacks),
            server: self.server_name.clone(),
        });
        Ok(Box::new(LibClient {
            api,
            callbacks,
            name,
            ports: Ports::default(),
        }))
    }
}

struct LibClient {
    api: &'static Api,
    callbacks: Arc<Callbacks>,
    name: String,
    ports: Ports,
}

impl LibClient {
    /// Calls `f` with the handle, or returns `None` if the client was closed because its server
    /// has gone.
    fn with_raw<R>(&self, f: impl FnOnce(Client) -> R) -> Option<R> {
        let open = lock(&OPEN);
        let mine = open
            .iter()
            .find(|e| Arc::ptr_eq(&e.callbacks, &self.callbacks))?;
        Some(f(mine.raw))
    }
}

/// The port buffers of one cycle of `frames` frames.
struct CycleIo<'a> {
    callbacks: &'a Callbacks,
    frames: usize,
}

impl CycleIo<'_> {
    /// The address of `len` samples of `port` from `offset`, if they are inside this cycle.
    fn samples(&self, port: NonNull<RawPort>, offset: usize, len: usize) -> Option<*mut f32> {
        if offset.checked_add(len)? > self.frames {
            return None;
        }
        // SAFETY: called inside the process callback with the client's own registered port and
        // the cycle's frame count, as JACK requires; the offset is inside the buffer.
        let start = unsafe { (self.callbacks.port_buffer)(port.as_ptr(), self.frames as u32) };
        (!start.is_null()).then(|| start.cast::<f32>().wrapping_add(offset))
    }
}

impl PortIo for CycleIo<'_> {
    fn read(&self, port: usize, offset: usize, dst: &mut [f32]) {
        let src = self.callbacks.ports().inputs.get(port);
        match src.and_then(|p| self.samples(*p, offset, dst.len())) {
            // SAFETY: `samples` checked that `dst.len()` samples are readable there; `dst` is
            // our own memory, so the two cannot overlap.
            Some(src) => unsafe {
                std::ptr::copy_nonoverlapping(src, dst.as_mut_ptr(), dst.len());
            },
            None => dst.fill(0.0),
        }
    }

    fn write(&mut self, port: usize, offset: usize, src: &[f32]) {
        let dst = self.callbacks.ports().outputs.get(port);
        if let Some(dst) = dst.and_then(|p| self.samples(*p, offset, src.len())) {
            // SAFETY: `samples` checked that `src.len()` samples are writable there; `src` is
            // our own memory, so the two cannot overlap.
            unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), dst, src.len()) };
        }
    }

    fn silence(&mut self) {
        for port in &self.callbacks.ports().outputs {
            if let Some(dst) = self.samples(*port, 0, self.frames) {
                // SAFETY: the buffer holds `frames` writable samples, and all-zero bytes are
                // the `f32` value 0.0.
                unsafe { std::ptr::write_bytes(dst, 0, self.frames) };
            }
        }
    }
}

/// # Safety
/// `arg` is the `Callbacks` that `open_client` registered, still alive.
unsafe fn callbacks<'a>(arg: *mut c_void) -> &'a Callbacks {
    // SAFETY: per the contract above; only shared access is ever made to it.
    unsafe { &*arg.cast::<Callbacks>() }
}

/// # Safety
/// As [`callbacks`].
unsafe extern "C" fn on_process(frames: u32, arg: *mut c_void) -> c_int {
    // SAFETY: the caller's contract.
    let callbacks = unsafe { callbacks(arg) };
    callbacks.in_cycle.store(true, Ordering::SeqCst);
    if !callbacks.ended.load(Ordering::SeqCst) {
        let frames = frames as usize;
        let mut io = CycleIo { callbacks, frames };
        callbacks.events.process(frames, &mut io);
    }
    callbacks.in_cycle.store(false, Ordering::SeqCst);
    0
}

/// # Safety
/// As [`callbacks`].
unsafe extern "C" fn on_xrun(arg: *mut c_void) -> c_int {
    // SAFETY: the caller's contract.
    unsafe { callbacks(arg) }.events.xrun();
    0
}

/// # Safety
/// As [`callbacks`].
unsafe extern "C" fn on_port_change(_port: u32, _registered: c_int, arg: *mut c_void) {
    // SAFETY: the caller's contract.
    unsafe { callbacks(arg) }.events.graph_changed();
}

/// # Safety
/// As [`callbacks`].
unsafe extern "C" fn on_client_change(_name: *const c_char, _registered: c_int, arg: *mut c_void) {
    // SAFETY: the caller's contract.
    unsafe { callbacks(arg) }.events.graph_changed();
}

/// # Safety
/// As [`callbacks`].
unsafe extern "C" fn on_shutdown(arg: *mut c_void) {
    // SAFETY: the caller's contract.
    let callbacks = unsafe { callbacks(arg) };
    if !callbacks.ended.swap(true, Ordering::SeqCst) {
        callbacks.events.shutdown();
    }
}

impl Drop for LibClient {
    fn drop(&mut self) {
        let mut open = lock(&OPEN);
        let mine = |e: &Entry| Arc::ptr_eq(&e.callbacks, &self.callbacks);
        if let Some(i) = open.iter().position(mine) {
            open.swap_remove(i).close(self.api);
        }
    }
}

impl JackClient for LibClient {
    fn name(&self) -> &str {
        &self.name
    }

    fn sample_rate(&self) -> u32 {
        // SAFETY: the client is open.
        self.with_raw(|raw| unsafe { (self.api.sample_rate)(raw) })
            .unwrap_or(0)
    }

    fn buffer_size(&self) -> u32 {
        // SAFETY: the client is open.
        self.with_raw(|raw| unsafe { (self.api.buffer_size)(raw) })
            .unwrap_or(0)
    }

    fn ports(&self) -> Vec<JackPort> {
        self.with_raw(|raw| self.list(raw)).unwrap_or_default()
    }

    fn register(&mut self, name: &str, direction: PortDirection) -> Result<(), JackError> {
        let flags = match direction {
            PortDirection::Input => PORT_IS_INPUT,
            PortDirection::Output => PORT_IS_OUTPUT,
        };
        let c_name = c_string(name);
        // SAFETY: the client is open and the strings outlive the call. The buffer size is
        // ignored for the built-in audio type.
        let port = self.with_raw(|raw| unsafe {
            (self.api.port_register)(raw, c_name.as_ptr(), AUDIO_TYPE.as_ptr(), flags, 0)
        });
        let port = port.and_then(NonNull::new);
        let port = port.ok_or_else(|| JackError::PortRegistration {
            port: name.to_owned(),
        })?;
        match direction {
            PortDirection::Input => self.ports.inputs.push(port),
            PortDirection::Output => self.ports.outputs.push(port),
        }
        Ok(())
    }

    fn activate(&mut self) -> Result<(), JackError> {
        if self.callbacks.ports.set(self.ports.clone()).is_err() {
            return Err(JackError::Activation);
        }
        let arg = Arc::as_ptr(&self.callbacks).cast_mut().cast::<c_void>();
        // SAFETY: the client is open and not active; `arg` is as in `open_client`.
        let ok = self.with_raw(|raw| unsafe {
            (self.api.set_process)(raw, on_process, arg) == 0 && (self.api.activate)(raw) == 0
        });
        if ok == Some(true) {
            Ok(())
        } else {
            Err(JackError::Activation)
        }
    }

    fn connect(&self, source: &str, destination: &str) -> Result<(), JackError> {
        // EEXIST means the ports were already connected, which is what was asked for.
        const EEXIST: c_int = 17;
        match self.route(self.api.connect, source, destination) {
            0 | EEXIST => Ok(()),
            _ => Err(connection_error(source, destination)),
        }
    }

    fn disconnect(&self, source: &str, destination: &str) -> Result<(), JackError> {
        match self.route(self.api.disconnect, source, destination) {
            0 => Ok(()),
            _ => Err(connection_error(source, destination)),
        }
    }

    fn latency(&self, direction: PortDirection) -> u32 {
        let (mode, ports) = match direction {
            PortDirection::Input => (CAPTURE_LATENCY, &self.ports.inputs),
            PortDirection::Output => (PLAYBACK_LATENCY, &self.ports.outputs),
        };
        let longest = |port: &NonNull<RawPort>| {
            let mut range = LatencyRange::default();
            // SAFETY: the port belongs to this client, which is open while `with_raw` runs
            // this, and `range` outlives the call.
            unsafe { (self.api.port_latency)(port.as_ptr(), mode, &raw mut range) };
            range.max
        };
        self.with_raw(|_| ports.iter().map(longest).max().unwrap_or(0))
            .unwrap_or(0)
    }
}

fn connection_error(source: &str, destination: &str) -> JackError {
    JackError::Connection {
        source: source.to_owned(),
        destination: destination.to_owned(),
    }
}

impl LibClient {
    /// Calls `jack_connect` or `jack_disconnect`.
    fn route(
        &self,
        call: unsafe extern "C" fn(Client, *const c_char, *const c_char) -> c_int,
        source: &str,
        destination: &str,
    ) -> c_int {
        let (from, to) = (c_string(source), c_string(destination));
        // SAFETY: the client is open and the strings outlive the call.
        self.with_raw(|raw| unsafe { call(raw, from.as_ptr(), to.as_ptr()) })
            .unwrap_or(-1)
    }

    /// Every audio port on the server. `raw` is this client's open handle.
    fn list(&self, raw: Client) -> Vec<JackPort> {
        // SAFETY: the client is open; a null name pattern matches every port.
        let list = unsafe { (self.api.get_ports)(raw, null(), AUDIO_TYPE.as_ptr(), 0) };
        let mut ports = Vec::new();
        if list.is_null() {
            return ports;
        }
        // SAFETY: `list` is a null-terminated array of C strings that stays valid until it is
        // freed below. A port can vanish meanwhile, so the lookup may return null.
        unsafe {
            let mut entry = list;
            while !(*entry).is_null() {
                let port = (self.api.port_by_name)(raw, *entry);
                if !port.is_null() {
                    let flags = (self.api.port_flags)(port) as c_ulong;
                    let direction = if flags & PORT_IS_INPUT != 0 {
                        PortDirection::Input
                    } else {
                        PortDirection::Output
                    };
                    let name = CStr::from_ptr(*entry).to_string_lossy().into_owned();
                    let physical = flags & PORT_IS_PHYSICAL != 0;
                    ports.push(JackPort::new(name, direction, physical));
                }
                entry = entry.add(1);
            }
            (self.api.free)(list.cast());
        }
        ports
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Silent;
    impl ClientEvents for Silent {
        fn shutdown(&self) {}
    }

    #[test]
    fn b1_without_a_server_the_real_library_reports_a_coded_error() {
        let server = LibJack::new(Some("syrp-no-server".to_owned()));
        let e = server.open_client("Syrp", Arc::new(Silent)).err().unwrap();
        // Which one depends on whether this machine has libjack.
        assert!(
            matches!(e, JackError::Unavailable | JackError::ServerNotRunning),
            "{e:?}"
        );
        assert!(lock(&OPEN).is_empty());
    }

    #[test]
    fn b1_port_buffers_are_read_and_written_only_inside_the_cycle() {
        /// Every port handle here is the address of its own 4-sample buffer.
        unsafe extern "C" fn buffer(port: *mut RawPort, _frames: u32) -> *mut c_void {
            port.cast()
        }
        let (mut source, mut sink) = ([1.0_f32, 2.0, 3.0, 4.0], [9.0_f32; 4]);
        let port = |b: &mut [f32; 4]| NonNull::from(b).cast::<RawPort>();
        let callbacks = Callbacks {
            events: Arc::new(Silent),
            ended: AtomicBool::new(false),
            in_cycle: AtomicBool::new(false),
            port_buffer: buffer,
            ports: OnceLock::from(Ports {
                inputs: vec![port(&mut source)],
                outputs: vec![port(&mut sink)],
            }),
        };
        let mut io = CycleIo {
            callbacks: &callbacks,
            frames: 4,
        };
        let mut two = [0.0; 2];
        io.read(0, 2, &mut two);
        assert_eq!(two, [3.0, 4.0]);
        // Past the end of the cycle, and a port that does not exist: silence.
        io.read(0, 3, &mut two);
        assert_eq!(two, [0.0; 2]);
        two = [5.0; 2];
        io.read(1, 0, &mut two);
        assert_eq!(two, [0.0; 2]);
        io.write(0, 1, &[6.0, 7.0]);
        io.write(0, 3, &[8.0, 8.0]);
        // SAFETY: `sink` is alive and nothing else uses it during this read.
        let written = unsafe { std::ptr::read_volatile(&raw const sink) };
        assert_eq!(written, [9.0, 6.0, 7.0, 9.0]);
        io.silence();
        // SAFETY: as above.
        let written = unsafe { std::ptr::read_volatile(&raw const sink) };
        assert_eq!(written, [0.0; 4]);
    }
}
