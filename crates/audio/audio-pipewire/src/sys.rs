//! The seam over the real libpipewire.
//!
//! Everything but the process callback runs on, or under the lock of, one `pw_thread_loop` per
//! connection. Lock order: the loop lock, then the graph's mutex; nothing here is called with
//! the graph locked.

mod api;

use std::cell::Cell;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::PipeWireError;
use crate::graph::{Feed, Global};
use crate::seam::{Clock, Link, NodeEvents, NodeSpec, PortIo, PwConnection, PwCore, PwNode, lock};
use api::{
    Api, Context, CoreEvents, CoreMethods, Dict, Filter, FilterEvents, Hook, IoClock,
    MetadataEvents, MetadataMethods, OwnedDict, Proxy, RegistryEvents, RegistryMethods, ThreadLoop,
    c_string, text,
};

/// How long the daemon may take to answer.
const ANSWER_LIMIT: Duration = Duration::from_secs(5);
/// `PW_ID_CORE`, the object that answers `sync`.
const CORE_ID: u32 = 0;
/// `SPA_ID_INVALID`.
const NO_ID: u32 = u32::MAX;
/// The interface version of registries, metadata objects and links.
const OBJECT_VERSION: u32 = 3;
const METADATA_TYPE: &CStr = c"PipeWire:Interface:Metadata";
/// `EPIPE`: the connection has ended.
const BROKEN_PIPE: c_int = 32;

/// Connects through the libpipewire installed on this machine.
pub(crate) struct LibPipeWire {
    remote: Option<String>,
}

impl LibPipeWire {
    pub(crate) fn new(remote: Option<String>) -> Self {
        LibPipeWire { remote }
    }
}

impl PwCore for LibPipeWire {
    fn connect(&self, feed: Arc<Feed>) -> Result<Arc<dyn PwConnection>, PipeWireError> {
        let api = Api::get().ok_or(PipeWireError::Unavailable)?;
        Ok(Arc::new(Connection::open(
            api,
            self.remote.as_deref(),
            feed,
        )?))
    }
}

/// A metadata object whose properties go to the feed.
struct Metadata {
    id: u32,
    name: String,
    proxy: *mut Proxy,
    hook: Box<Hook>,
    feed: Arc<Feed>,
}

/// What the loop thread's callbacks use. It has a fixed address while the loop exists.
struct LoopState {
    api: &'static Api,
    main_loop: *mut ThreadLoop,
    registry: Cell<*mut Proxy>,
    feed: Arc<Feed>,
    /// The sequence number of the latest answered `sync`.
    answered: AtomicI32,
    broken: AtomicBool,
    /// Boxed, because each entry is the user data of its own listener.
    #[expect(clippy::vec_box, reason = "the library keeps a pointer to each entry")]
    metadata: Mutex<Vec<Box<Metadata>>>,
}

/// A connection to a daemon and the thread that serves it.
struct Connection {
    api: &'static Api,
    main_loop: *mut ThreadLoop,
    context: *mut Context,
    core: *mut Proxy,
    registry: *mut Proxy,
    state: *mut LoopState,
    hooks: [Box<Hook>; 2],
}

// SAFETY: the pointers are used only while the loop lock is held, except the loop pointer, whose
// lock functions are made for use from any thread, and in `drop`, which has exclusive access.
unsafe impl Send for Connection {}
// SAFETY: as above.
unsafe impl Sync for Connection {}

/// Holds a thread loop's lock.
struct LoopLock<'a>(&'a Connection);

impl Drop for LoopLock<'_> {
    fn drop(&mut self) {
        // SAFETY: this value was made by `Connection::lock`, on this thread.
        unsafe { (self.0.api.loop_unlock)(self.0.main_loop) }
    }
}

/// The method table of `proxy`, with the object to pass to its methods.
///
/// # Safety
/// `proxy` is a live proxy whose interface has the method table `M`.
unsafe fn methods<'a, M>(proxy: *mut Proxy) -> (&'a M, *mut c_void) {
    // SAFETY: the caller's contract; every proxy starts with a `spa_interface`.
    unsafe { (&*(*proxy).funcs.cast::<M>(), (*proxy).data) }
}

impl Connection {
    fn open(
        api: &'static Api,
        remote: Option<&str>,
        feed: Arc<Feed>,
    ) -> Result<Self, PipeWireError> {
        // SAFETY: the name is a C string and null properties are allowed.
        let main_loop = unsafe { (api.loop_new)(c"syrp-pipewire".as_ptr(), std::ptr::null()) };
        if main_loop.is_null() {
            return Err(PipeWireError::Unavailable);
        }
        let state = Box::new(LoopState {
            api,
            main_loop,
            registry: Cell::new(null_mut()),
            feed,
            answered: AtomicI32::new(-1),
            broken: AtomicBool::new(false),
            metadata: Mutex::default(),
        });
        // From here on dropping `this` cleans up whatever exists.
        let mut this = Connection {
            api,
            main_loop,
            context: null_mut(),
            core: null_mut(),
            registry: null_mut(),
            state: Box::into_raw(state),
            hooks: [Hook::new(), Hook::new()],
        };
        // SAFETY: the loop is valid and not running yet, and `context_new` takes the properties.
        this.context = unsafe {
            let inner = (api.loop_get)(main_loop);
            let realtime = api.properties(&[("config.name", "client-rt.conf")]);
            let context = (api.context_new)(inner, realtime, 0);
            if context.is_null() {
                // A machine may lack the real-time configuration; the default one also works.
                (api.context_new)(inner, null_mut(), 0)
            } else {
                context
            }
        };
        // SAFETY: the loop is valid.
        if this.context.is_null() || unsafe { (api.loop_start)(main_loop) } < 0 {
            return Err(PipeWireError::Unavailable);
        }
        this.connect(remote)?;
        // The first answer follows the registry's objects, which bind the metadata; the second
        // follows the metadata's properties.
        this.round_trip()?;
        this.round_trip()?;
        Ok(this)
    }

    fn lock(&self) -> LoopLock<'_> {
        // SAFETY: the loop is valid as long as `self`; its lock is recursive.
        unsafe { (self.api.loop_lock)(self.main_loop) };
        LoopLock(self)
    }

    fn connect(&mut self, remote: Option<&str>) -> Result<(), PipeWireError> {
        let api = self.api;
        let entries: Vec<_> = remote.iter().map(|r| ("remote.name", *r)).collect();
        // SAFETY: as `Connection::lock`, spelled out because `self` changes meanwhile.
        unsafe { (api.loop_lock)(self.main_loop) };
        // SAFETY: the context is valid and the loop locked. `context_connect` takes the
        // properties. The hooks are boxed and `state` is a leaked box; `drop` frees both only
        // after the loop thread has ended and the proxies are gone.
        let connected = unsafe {
            self.core = (api.context_connect)(self.context, api.properties(&entries), 0);
            if self.core.is_null() {
                false
            } else {
                let (core, object) = methods::<CoreMethods>(self.core);
                let data = self.state.cast::<c_void>();
                (core.add_listener)(object, &raw mut *self.hooks[0], CORE_EVENTS, data);
                self.registry = (core.get_registry)(object, OBJECT_VERSION, 0);
                if !self.registry.is_null() {
                    (*self.state).registry.set(self.registry);
                    let (registry, object) = methods::<RegistryMethods>(self.registry);
                    let hook = &raw mut *self.hooks[1];
                    (registry.add_listener)(object, hook, REGISTRY_EVENTS, data);
                }
                !self.registry.is_null()
            }
        };
        // SAFETY: locked above, on this thread.
        unsafe { (api.loop_unlock)(self.main_loop) };
        connected
            .then_some(())
            .ok_or(PipeWireError::DaemonNotRunning)
    }

    /// Waits until the daemon has handled everything sent so far.
    fn round_trip(&self) -> Result<(), PipeWireError> {
        let deadline = Instant::now() + ANSWER_LIMIT;
        let _lock = self.lock();
        // SAFETY: `state` lives as long as `self`, and only shared references to it exist.
        let state = unsafe { &*self.state };
        // SAFETY: the core proxy is live and the loop locked.
        let sequence = unsafe {
            let (core, object) = methods::<CoreMethods>(self.core);
            (core.sync)(object, CORE_ID, 0)
        };
        while state.answered.load(Ordering::Relaxed) != sequence {
            if state.broken.load(Ordering::Relaxed) {
                return Err(PipeWireError::DaemonNotRunning);
            }
            if Instant::now() > deadline {
                return Err(PipeWireError::Timeout {
                    step: "listing the graph",
                });
            }
            // SAFETY: the loop is locked, and waiting releases the lock. The wait is in seconds.
            unsafe { (self.api.loop_timed_wait)(self.main_loop, 1) };
        }
        Ok(())
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let api = self.api;
        // SAFETY: nodes keep the connection alive, so none is left. Stopping the loop (allowed
        // even if it never started) joins its thread, so nothing else uses the objects, which
        // go in the reverse order of their creation. The listeners' memory goes last.
        unsafe {
            (api.loop_stop)(self.main_loop);
            for m in lock(&(*self.state).metadata).iter() {
                (api.proxy_destroy)(m.proxy);
            }
            if !self.registry.is_null() {
                (api.proxy_destroy)(self.registry);
            }
            if !self.core.is_null() {
                (api.core_disconnect)(self.core);
            }
            if !self.context.is_null() {
                (api.context_destroy)(self.context);
            }
            (api.loop_destroy)(self.main_loop);
            drop(Box::from_raw(self.state));
        }
    }
}

const CORE_EVENTS: &CoreEvents = &CoreEvents {
    version: 0,
    info: std::ptr::null(),
    done: on_done,
    ping: std::ptr::null(),
    error: on_error,
    unused: [std::ptr::null(); 4],
};

const REGISTRY_EVENTS: &RegistryEvents = &RegistryEvents {
    version: 0,
    global: on_global,
    global_remove: on_global_remove,
};

const METADATA_EVENTS: &MetadataEvents = &MetadataEvents {
    version: 0,
    property: on_property,
};

const FILTER_EVENTS: &FilterEvents = &FilterEvents {
    version: 0,
    destroy: std::ptr::null(),
    state_changed: on_state_changed,
    unused: [std::ptr::null(); 4],
    process: on_process,
    drained: std::ptr::null(),
};

unsafe extern "C" fn on_done(data: *mut c_void, id: u32, sequence: c_int) {
    // SAFETY: `data` is the connection's `LoopState`, which outlives the loop.
    let state = unsafe { &*data.cast::<LoopState>() };
    if id == CORE_ID {
        state.answered.store(sequence, Ordering::Relaxed);
        // SAFETY: this runs on the loop's thread, which holds its lock.
        unsafe { (state.api.loop_signal)(state.main_loop, false) };
    }
}

unsafe extern "C" fn on_error(
    data: *mut c_void,
    id: u32,
    _sequence: c_int,
    result: c_int,
    _message: *const c_char,
) {
    // SAFETY: as in `on_done`.
    let state = unsafe { &*data.cast::<LoopState>() };
    if id == CORE_ID && result == -BROKEN_PIPE {
        state.broken.store(true, Ordering::Relaxed);
        state.feed.disconnected();
        // SAFETY: as in `on_done`.
        unsafe { (state.api.loop_signal)(state.main_loop, false) };
    }
}

unsafe extern "C" fn on_global(
    data: *mut c_void,
    id: u32,
    _permissions: u32,
    kind: *const c_char,
    _version: u32,
    properties: *const Dict,
) {
    // SAFETY: as in `on_done`.
    let state = unsafe { &*data.cast::<LoopState>() };
    // SAFETY: a null or valid dictionary, which stays unchanged during this call.
    let items = unsafe {
        match properties.as_ref() {
            Some(d) if d.n_items > 0 => std::slice::from_raw_parts(d.items, d.n_items as usize),
            _ => &[],
        }
    };
    let get = |key: &str| {
        // SAFETY: a dictionary's strings are null or C strings, unchanged during this call.
        let found = items.iter().find(|i| unsafe { text(i.key) } == Some(key))?;
        // SAFETY: as above.
        unsafe { text(found.value) }
    };
    // SAFETY: the interface type is a C string.
    let kind = unsafe { text(kind) }.unwrap_or_default();
    let Some(global) = Global::parse(id, kind, get) else {
        return;
    };
    if let Global::Metadata { id, name } = &global
        && (name == "default" || name == "settings")
    {
        bind_metadata(state, *id, name);
    }
    state.feed.added(global);
}

/// Subscribes to a metadata object. Runs on the loop thread.
fn bind_metadata(state: &LoopState, id: u32, name: &str) {
    // SAFETY: the registry is live while it sends events, and this is the loop thread.
    let proxy = unsafe {
        let (registry, object) = methods::<RegistryMethods>(state.registry.get());
        (registry.bind)(object, id, METADATA_TYPE.as_ptr(), OBJECT_VERSION, 0)
    };
    if proxy.is_null() {
        return;
    }
    let mut metadata = Box::new(Metadata {
        id,
        name: name.to_owned(),
        proxy,
        hook: Hook::new(),
        feed: Arc::clone(&state.feed),
    });
    let hook = &raw mut *metadata.hook;
    let data = (&raw mut *metadata).cast::<c_void>();
    // The list owns the box from here on; its address does not change.
    lock(&state.metadata).push(metadata);
    // SAFETY: the proxy is new and live. The hook and the entry stay in place until the proxy
    // is destroyed, in `on_global_remove` or when the connection drops.
    unsafe {
        let (methods, object) = methods::<MetadataMethods>(proxy);
        (methods.add_listener)(object, hook, METADATA_EVENTS, data);
    }
}

unsafe extern "C" fn on_global_remove(data: *mut c_void, id: u32) {
    // SAFETY: as in `on_done`.
    let state = unsafe { &*data.cast::<LoopState>() };
    lock(&state.metadata).retain(|m| {
        if m.id == id {
            // SAFETY: the proxy is ours and still live, and this is the loop thread.
            unsafe { (state.api.proxy_destroy)(m.proxy) };
        }
        m.id != id
    });
    state.feed.removed(id);
}

unsafe extern "C" fn on_property(
    data: *mut c_void,
    _subject: u32,
    key: *const c_char,
    _kind: *const c_char,
    value: *const c_char,
) -> c_int {
    // SAFETY: `data` is the `Metadata` entry this listener was added for, and the strings are
    // null or valid during this call.
    let (metadata, key, value) = unsafe { (&*data.cast::<Metadata>(), text(key), text(value)) };
    metadata.feed.metadata(&metadata.name, key, value);
    0
}

/// One port of a filter and its buffer in the current cycle.
struct FilterPort {
    port: *mut c_void,
    /// Set at the start of each cycle; null while the port has no buffer.
    buffer: Cell<*mut f32>,
}

/// What the process callback uses. It has a fixed address while the filter exists.
struct FilterState {
    api: &'static Api,
    events: NodeEvents,
    inputs: Vec<FilterPort>,
    outputs: Vec<FilterPort>,
}

struct FilterNode {
    connection: Arc<Connection>,
    filter: *mut Filter,
    state: *mut FilterState,
    _hook: Box<Hook>,
    links: Vec<*mut Proxy>,
}

// SAFETY: the pointers are used only under the loop lock of `connection`, which any thread may
// take.
unsafe impl Send for FilterNode {}

impl PwConnection for Connection {
    fn open_node(
        self: Arc<Self>,
        spec: &NodeSpec,
        events: NodeEvents,
    ) -> Result<Box<dyn PwNode>, PipeWireError> {
        let api = self.api;
        let latency = format!("{}/{}", spec.frames, spec.rate);
        let rate = format!("1/{}", spec.rate);
        let mut properties = vec![
            ("node.name", spec.name.as_str()),
            ("node.description", spec.name.as_str()),
            ("media.type", "Audio"),
            ("media.category", "Duplex"),
            ("media.role", "DSP"),
            ("node.latency", &latency),
            ("node.rate", &rate),
        ];
        if spec.inputs.is_empty() && spec.outputs.is_empty() {
            // Without a link nothing else would run the node.
            properties.push(("node.always-process", "true"));
        }
        let guard = self.lock();
        let name = c_string(&spec.name);
        // SAFETY: the core is live and the loop locked; `filter_new` copies the name and takes
        // the properties.
        let filter =
            unsafe { (api.filter_new)(self.core, name.as_ptr(), api.properties(&properties)) };
        if filter.is_null() {
            return Err(PipeWireError::NodeRefused);
        }
        let add = |direction: c_int, names: &[String]| -> Vec<FilterPort> {
            let add_one = |name: &String| {
                let properties = api.properties(&[
                    ("format.dsp", "32 bit float mono audio"),
                    ("port.name", name),
                ]);
                // SAFETY: the filter is live and the loop locked; the call takes the
                // properties and needs no format parameters for a DSP port.
                let port = unsafe {
                    let map_buffers = 1;
                    let none = std::ptr::null();
                    (api.filter_add_port)(filter, direction, map_buffers, 0, properties, none, 0)
                };
                FilterPort {
                    port,
                    buffer: Cell::new(null_mut()),
                }
            };
            names.iter().map(add_one).collect()
        };
        let state = FilterState {
            api,
            events,
            inputs: add(0, &spec.inputs),
            outputs: add(1, &spec.outputs),
        };
        let complete = state.inputs.iter().chain(&state.outputs);
        let complete = complete.map(|p| p.port).all(|p| !p.is_null());
        let state = Box::into_raw(Box::new(state));
        let mut hook = Hook::new();
        // SAFETY: the filter is live and the loop locked. The hook and the state stay in place
        // until the filter is destroyed.
        let result = unsafe {
            (api.filter_add_listener)(filter, &raw mut *hook, FILTER_EVENTS, state.cast());
            let realtime_process = 1 << 2;
            (api.filter_connect)(filter, realtime_process, std::ptr::null(), 0)
        };
        drop(guard);
        // Dropping the node cleans up.
        let node = FilterNode {
            connection: self,
            filter,
            state,
            _hook: hook,
            links: Vec::new(),
        };
        if !complete || result < 0 {
            return Err(PipeWireError::NodeRefused);
        }
        Ok(Box::new(node))
    }
}

impl PwNode for FilterNode {
    fn id(&self) -> Option<u32> {
        let _lock = self.connection.lock();
        // SAFETY: the filter is live and the loop locked.
        let id = unsafe { (self.connection.api.filter_node_id)(self.filter) };
        (id != NO_ID).then_some(id)
    }

    fn link(&mut self, link: Link) -> Result<(), PipeWireError> {
        let ((from_node, from_port), (to_node, to_port)) = link;
        let ids = [from_node, from_port, to_node, to_port].map(|id| id.to_string());
        let properties = OwnedDict::new(&[
            ("link.output.node", &ids[0]),
            ("link.output.port", &ids[1]),
            ("link.input.node", &ids[2]),
            ("link.input.port", &ids[3]),
        ]);
        let _lock = self.connection.lock();
        // SAFETY: the core is live and the loop locked; the call copies its strings.
        let proxy = unsafe {
            let (core, object) = methods::<CoreMethods>(self.connection.core);
            (core.create_object)(
                object,
                c"link-factory".as_ptr(),
                c"PipeWire:Interface:Link".as_ptr(),
                OBJECT_VERSION,
                properties.as_ptr(),
                0,
            )
        };
        if proxy.is_null() {
            return Err(PipeWireError::LinkFailed);
        }
        self.links.push(proxy);
        Ok(())
    }
}

impl Drop for FilterNode {
    fn drop(&mut self) {
        let api = self.connection.api;
        let _lock = self.connection.lock();
        // SAFETY: the objects are live and the loop locked. Destroying the filter takes it off
        // the data thread before it returns, so nothing uses the state afterwards.
        unsafe {
            for link in &self.links {
                (api.proxy_destroy)(*link);
            }
            (api.filter_destroy)(self.filter);
            drop(Box::from_raw(self.state));
        }
    }
}

unsafe extern "C" fn on_state_changed(
    data: *mut c_void,
    _old: c_int,
    state: c_int,
    _error: *const c_char,
) {
    // `PW_FILTER_STATE_ERROR` is -1 and `PW_FILTER_STATE_UNCONNECTED` is 0.
    if state <= 0 {
        // SAFETY: `data` is the filter's `FilterState`, which outlives the filter.
        unsafe { &*data.cast::<FilterState>() }.events.failed();
    }
}

unsafe extern "C" fn on_process(data: *mut c_void, position: *const IoClock) {
    // SAFETY: as in `on_state_changed`; the position is null or valid during this call.
    let (state, clock) = unsafe { (&*data.cast::<FilterState>(), position.as_ref()) };
    let Some(clock) = clock else { return };
    let clock = Clock {
        rate: clock.rate.denom,
        frames: u32::try_from(clock.duration).unwrap_or(0),
        delay: clock.delay,
        xrun: clock.xrun,
    };
    // Asking for a port's buffer also queues it, so this happens exactly once per cycle.
    for p in state.inputs.iter().chain(&state.outputs) {
        // SAFETY: the port belongs to the live filter, and this is its data thread.
        let buffer = unsafe { (state.api.filter_dsp_buffer)(p.port, clock.frames) };
        p.buffer.set(buffer.cast());
    }
    let mut io = FilterIo {
        state,
        frames: clock.frames as usize,
    };
    state.events.process(clock, &mut io);
}

/// The buffers of one cycle of `frames` frames.
struct FilterIo<'a> {
    state: &'a FilterState,
    frames: usize,
}

impl PortIo for FilterIo<'_> {
    fn read(&self, port: usize, offset: usize, dst: &mut [f32]) {
        let buffer = self.state.inputs.get(port).map(|p| p.buffer.get());
        match buffer.filter(|b| !b.is_null() && offset + dst.len() <= self.frames) {
            // SAFETY: the buffer holds `frames` samples during this cycle, and the range was
            // checked against that.
            Some(b) => unsafe { b.add(offset).copy_to(dst.as_mut_ptr(), dst.len()) },
            // An unlinked port has no buffer.
            None => dst.fill(0.0),
        }
    }

    fn write(&mut self, port: usize, offset: usize, src: &[f32]) {
        let buffer = self.state.outputs.get(port).map(|p| p.buffer.get());
        if let Some(b) = buffer.filter(|b| !b.is_null() && offset + src.len() <= self.frames) {
            // SAFETY: as in `read`; the graph lets only this node write the buffer.
            unsafe { b.add(offset).copy_from(src.as_ptr(), src.len()) };
        }
    }

    fn silence(&mut self) {
        for b in self.state.outputs.iter().map(|p| p.buffer.get()) {
            if !b.is_null() {
                // SAFETY: as in `write`, for the whole cycle.
                unsafe { b.write_bytes(0, self.frames) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Engine;
    use crate::seam::Signal;

    #[test]
    fn b1_without_a_daemon_the_real_library_reports_a_coded_error() {
        let core = LibPipeWire::new(Some("syrp-no-daemon".to_owned()));
        let e = core.connect(Arc::new(Feed::new(Arc::default()))).err();
        // Which one depends on whether this machine has libpipewire.
        let expected = [PipeWireError::Unavailable, PipeWireError::DaemonNotRunning];
        assert!(e.as_ref().is_some_and(|e| expected.contains(e)), "{e:?}");
    }

    #[test]
    fn b1_port_buffers_are_read_and_written_only_inside_the_cycle() {
        let Some(api) = Api::get() else {
            eprintln!("skipped: libpipewire is not installed");
            return;
        };
        let (mut source, mut sink) = ([1.0_f32, 2.0, 3.0, 4.0], [9.0_f32; 4]);
        let port = |b: *mut [f32; 4]| FilterPort {
            port: b.cast(),
            buffer: Cell::new(b.cast()),
        };
        let state = FilterState {
            api,
            events: NodeEvents {
                engine: Arc::new(Engine::new()),
                signal: Arc::new(Signal::default()),
            },
            inputs: vec![port(&raw mut source)],
            outputs: vec![port(&raw mut sink)],
        };
        let mut io = FilterIo {
            state: &state,
            frames: 4,
        };
        let mut two = [0.0; 2];
        io.read(0, 2, &mut two);
        assert_eq!(two, [3.0, 4.0]);
        // Past the end of the cycle, and a port that does not exist: silence.
        io.read(0, 3, &mut two);
        assert_eq!(two, [0.0; 2]);
        io.write(0, 1, &[6.0, 7.0]);
        io.write(0, 3, &[8.0, 8.0]);
        io.write(1, 0, &[8.0]);
        // SAFETY: `sink` is alive and nothing else uses it during this read.
        let written = unsafe { std::ptr::read_volatile(&raw const sink) };
        assert_eq!(written, [9.0, 6.0, 7.0, 9.0]);
        io.silence();
        // SAFETY: as above.
        let written = unsafe { std::ptr::read_volatile(&raw const sink) };
        assert_eq!(written, [0.0; 4]);
    }
}
