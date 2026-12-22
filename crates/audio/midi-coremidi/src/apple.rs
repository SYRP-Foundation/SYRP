// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The CoreMIDI device type and its ports.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, TryLockError, Weak, mpsc};
use std::thread;

use block2::RcBlock;
use objc2_core_foundation::{CFRetained, CFRunLoop, CFString};
use objc2_core_midi::{
    MIDIClientCreateWithBlock, MIDIDestinationCreateWithProtocol, MIDIEndpointDispose,
    MIDIEndpointRef, MIDIEventList, MIDIGetDestination, MIDIGetNumberOfDestinations,
    MIDIGetNumberOfSources, MIDIGetSource, MIDIInputPortCreateWithProtocol, MIDINotification,
    MIDIObjectGetIntegerProperty, MIDIObjectGetStringProperty, MIDIOutputPortCreate,
    MIDIPortConnectSource, MIDIPortDisconnectSource, MIDIPortDispose, MIDIPortRef, MIDIProtocolID,
    MIDIReceivedEventList, MIDISendEventList, MIDISourceCreateWithProtocol, kMIDIObjectNotFound,
    kMIDIPropertyDisplayName, kMIDIPropertyOffline, kMIDIPropertyUniqueID, kMIDIServerStartErr,
};
use syrp_device_api::{
    DeviceChangeNotifier, DeviceError, DeviceId, DeviceInfo, MidiDeviceType, MidiInput,
    MidiInputCallback, MidiOutput,
};
use syrp_midi::{MidiMessage, UmpPacket};

mod ump;

pub use ump::{UmpInput, UmpInputCallback, UmpOutput, VirtualUmpEndpoint};

use crate::event_list::{EventList, read_event_list};
use crate::registry::{Direction, Endpoint, reconcile};
use crate::{CoreMidiError, HostClock, UmpDecoder, encode_message};

/// Locks a mutex whose data stays consistent even if a holder panicked.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Turns a non-zero `OSStatus` into an error.
fn check(status: i32, error: impl FnOnce(i32) -> CoreMidiError) -> Result<(), CoreMidiError> {
    if status == 0 {
        Ok(())
    } else {
        Err(error(status))
    }
}

#[repr(C)]
struct TimebaseInfo {
    numer: u32,
    denom: u32,
}

// SAFETY: these are the documented signatures of two functions in the system library, which
// every Apple program links. `mach_absolute_time` has no preconditions.
unsafe extern "C" {
    safe fn mach_absolute_time() -> u64;
    fn mach_timebase_info(info: *mut TimebaseInfo) -> i32;
}

impl HostClock {
    /// This machine's host clock.
    /// ```
    /// let clock = syrp_midi_coremidi::HostClock::system();
    /// assert!(clock.now() > 0.0);
    /// ```
    #[must_use]
    pub fn system() -> Self {
        let mut info = TimebaseInfo { numer: 0, denom: 0 };
        // SAFETY: `info` is a valid, writable `mach_timebase_info_data_t` for the call.
        let status = unsafe { mach_timebase_info(&raw mut info) };
        let clock = if status == 0 {
            HostClock::new(info.numer, info.denom)
        } else {
            None
        };
        // The call does not fail in practice; ticks of one nanosecond are its Intel answer.
        clock.or(HostClock::new(1, 1)).expect("1/1 is a valid rate")
    }

    /// The time now, in seconds, on the clock that stamps incoming messages.
    /// ```
    /// let clock = syrp_midi_coremidi::HostClock::system();
    /// let before = clock.now();
    /// assert!(clock.now() >= before);
    /// ```
    #[must_use]
    pub fn now(self) -> f64 {
        self.seconds(mach_absolute_time())
    }
}

/// The process's one CoreMIDI client. Apple advises against disposing of clients, since the
/// MIDI server may then exit, so it lives until the process ends.
struct Client {
    client: u32,
    /// Held while endpoints are listed and compared, so that results apply in order.
    scan: Mutex<()>,
    /// A notification arrived that no scan has covered yet.
    dirty: AtomicBool,
    known: Mutex<Vec<Endpoint>>,
    listeners: Mutex<Vec<Weak<Shared>>>,
}

static CLIENT: OnceLock<Client> = OnceLock::new();

impl Client {
    /// The client, created on first use. A failure is not remembered: the next call retries.
    fn get() -> Result<&'static Client, CoreMidiError> {
        static CREATE: Mutex<()> = Mutex::new(());
        if let Some(client) = CLIENT.get() {
            return Ok(client);
        }
        let _creating = lock(&CREATE);
        if let Some(client) = CLIENT.get() {
            return Ok(client);
        }
        // CoreMIDI may deliver notifications through the run loop of the thread that makes the
        // first client, and the caller's thread may never run one. This thread does.
        let failed = CoreMidiError::ClientCreate {
            status: kMIDIServerStartErr,
        };
        let (sender, receiver) = mpsc::channel();
        thread::Builder::new()
            .name("syrp-coremidi".into())
            .spawn(move || {
                let created = create_client();
                let run = created.is_ok();
                if sender.send(created).is_ok() && run {
                    CFRunLoop::run();
                }
            })
            .map_err(|_| failed)?;
        let client = receiver.recv().map_err(|_| failed)??;
        Ok(CLIENT.get_or_init(|| Client {
            client,
            scan: Mutex::new(()),
            dirty: AtomicBool::new(false),
            known: Mutex::default(),
            listeners: Mutex::default(),
        }))
    }

    /// Lists the endpoints now and reports what changed.
    fn refresh(&self) {
        let scanning = lock(&self.scan);
        self.dirty.store(false, Ordering::SeqCst);
        self.scan();
        drop(scanning);
        self.scan_if_dirty();
    }

    /// Handles a setup notification. Never waits for another scan: whoever is scanning sees
    /// the flag and scans again, so CoreMIDI's notification thread cannot deadlock with a
    /// thread that is inside CoreMIDI.
    fn setup_changed(&self) {
        self.dirty.store(true, Ordering::SeqCst);
        self.scan_if_dirty();
    }

    fn scan_if_dirty(&self) {
        while self.dirty.load(Ordering::SeqCst) {
            let _scanning = match self.scan.try_lock() {
                Ok(guard) => guard,
                Err(TryLockError::Poisoned(e)) => e.into_inner(),
                Err(TryLockError::WouldBlock) => return,
            };
            if self.dirty.swap(false, Ordering::SeqCst) {
                self.scan();
            }
        }
    }

    /// The caller holds `scan`.
    fn scan(&self) {
        let found = endpoints();
        let changes = reconcile(&mut lock(&self.known), found);
        if changes.is_empty() {
            return;
        }
        let mut listeners = lock(&self.listeners);
        listeners.retain(|l| l.strong_count() > 0);
        for shared in listeners.iter().filter_map(Weak::upgrade) {
            if let Some(notifier) = &*lock(&shared.notifier) {
                changes.iter().for_each(|c| notifier.notify(c.clone()));
            }
        }
    }

    /// Describes a virtual endpoint this process has just made, and reports it as added.
    fn created(
        &self,
        status: i32,
        object: MIDIEndpointRef,
        direction: Direction,
    ) -> Result<Endpoint, CoreMidiError> {
        check(status, |status| CoreMidiError::EndpointCreate { status })?;
        self.refresh();
        endpoint(object, direction).ok_or_else(|| {
            // SAFETY: takes no pointers, and nothing else uses the new endpoint.
            unsafe { MIDIEndpointDispose(object) };
            CoreMidiError::EndpointCreate {
                status: kMIDIObjectNotFound,
            }
        })
    }

    fn list(&self, direction: Direction) -> Vec<DeviceInfo> {
        self.refresh();
        let known = lock(&self.known);
        let matching = known.iter().filter(|e| e.direction == direction);
        matching.map(|e| e.info.clone()).collect()
    }

    fn find(&self, id: &DeviceId, direction: Direction) -> Option<Endpoint> {
        self.refresh();
        self.known(id, direction)
    }

    /// Finds an endpoint of the last listing.
    fn known(&self, id: &DeviceId, direction: Direction) -> Option<Endpoint> {
        let known = lock(&self.known);
        let mut matching = known.iter().filter(|e| e.direction == direction);
        matching.find(|e| e.info.id() == id).cloned()
    }
}

fn create_client() -> Result<u32, CoreMidiError> {
    // The block is told what changed, but hardware can go offline without its endpoints being
    // removed, so every notification leads to a fresh comparison instead.
    let notify = RcBlock::new(|_: NonNull<MIDINotification>| {
        if let Some(client) = CLIENT.get() {
            client.setup_changed();
        }
    });
    let mut client = 0;
    // SAFETY: `client` is writable for the call. The block matches `MIDINotifyBlock`, captures
    // nothing (so it may run on any thread), and is retained by CoreMIDI, which copies it.
    let status = unsafe {
        MIDIClientCreateWithBlock(
            &CFString::from_static_str("Syrp"),
            NonNull::from(&mut client),
            RcBlock::as_ptr(&notify),
        )
    };
    check(status, |status| CoreMidiError::ClientCreate { status })?;
    Ok(client)
}

/// Every endpoint that is online now.
fn endpoints() -> Vec<Endpoint> {
    // SAFETY: these take no pointers; an index that has gone out of range gives a null
    // reference, which `endpoint` skips.
    let sources = unsafe { (0..MIDIGetNumberOfSources()).map(|i| MIDIGetSource(i)) };
    // SAFETY: as above.
    let destinations = unsafe { (0..MIDIGetNumberOfDestinations()).map(|i| MIDIGetDestination(i)) };
    let inputs = sources.filter_map(|object| endpoint(object, Direction::Input));
    let outputs = destinations.filter_map(|object| endpoint(object, Direction::Output));
    inputs.chain(outputs).collect()
}

fn endpoint(object: MIDIEndpointRef, direction: Direction) -> Option<Endpoint> {
    // SAFETY: the property names are constants that CoreMIDI initialises when it is loaded.
    let (unique_id, display_name, offline) = unsafe {
        (
            kMIDIPropertyUniqueID,
            kMIDIPropertyDisplayName,
            kMIDIPropertyOffline,
        )
    };
    if object == 0 || integer(object, offline).is_some_and(|offline| offline != 0) {
        return None;
    }
    let id = integer(object, unique_id)?;
    let name = string(object, display_name).unwrap_or_default();
    Some(Endpoint::new(object, direction, id, name))
}

fn integer(object: MIDIEndpointRef, property: &CFString) -> Option<i32> {
    let mut value = 0;
    // SAFETY: `value` is writable for the call; an object that has gone gives an error status.
    let status =
        unsafe { MIDIObjectGetIntegerProperty(object, property, NonNull::from(&mut value)) };
    (status == 0).then_some(value)
}

fn string(object: MIDIEndpointRef, property: &CFString) -> Option<String> {
    let mut value: *const CFString = ptr::null();
    // SAFETY: `value` is writable for the call; an object that has gone gives an error status.
    let status =
        unsafe { MIDIObjectGetStringProperty(object, property, NonNull::from(&mut value)) };
    let value = NonNull::new(value.cast_mut()).filter(|_| status == 0)?;
    // SAFETY: on success the string is valid and the caller owns one reference to it, which
    // `CFRetained` releases.
    Some(unsafe { CFRetained::from_raw(value) }.to_string())
}

/// State the client reaches after a [`CoreMidiDeviceType`] is shared or dropped.
#[derive(Default)]
struct Shared {
    notifier: Mutex<Option<DeviceChangeNotifier>>,
    error: Mutex<Option<CoreMidiError>>,
}

impl Shared {
    /// Records `error` for `take_error` and gives the contract's nearest equivalent.
    fn note(&self, error: CoreMidiError) -> DeviceError {
        if let CoreMidiError::Device(error) = error {
            return error;
        }
        *lock(&self.error) = Some(error);
        error.into()
    }
}

/// CoreMIDI as a [`MidiDeviceType`], on macOS and iOS.
///
/// Inputs are CoreMIDI sources and outputs are destinations. A port's id is the endpoint's
/// unique id in decimal, which CoreMIDI keeps across restarts; its name is the display name.
/// Endpoints that are offline are not listed. The process's CoreMIDI client is created on
/// first use and shared by every value of this type.
///
/// Message timestamps are seconds on [`HostClock::system`]. A callback that panics receives
/// nothing more.
/// ```
/// use syrp_device_api::MidiDeviceType;
/// let midi = syrp_midi_coremidi::CoreMidiDeviceType::new();
/// for input in midi.inputs() {
///     println!("{} ({})", input.name(), input.id());
/// }
/// ```
#[doc(alias = "MidiDeviceListConnection")]
#[derive(Default)]
pub struct CoreMidiDeviceType {
    shared: Arc<Shared>,
    /// Whether the client knows `shared`.
    listening: Mutex<bool>,
}

impl CoreMidiDeviceType {
    /// The CoreMIDI backend. Does not touch CoreMIDI yet.
    /// ```
    /// let _midi = syrp_midi_coremidi::CoreMidiDeviceType::new();
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes the most recent error, with the `OSStatus` that the contract's `DeviceError`
    /// cannot carry. Problems in incoming data are only reported here.
    /// ```
    /// assert_eq!(syrp_midi_coremidi::CoreMidiDeviceType::new().take_error(), None);
    /// ```
    pub fn take_error(&self) -> Option<CoreMidiError> {
        lock(&self.shared.error).take()
    }

    /// Creates a MIDI input for other applications to send to: a virtual destination called
    /// `name`, which they see among their outputs. It delivers to `callback` once started and
    /// disappears when dropped. CoreMIDI chooses its id, which differs each time.
    ///
    /// On iOS the app needs the audio background mode.
    ///
    /// # Errors
    /// [`CoreMidiError::ClientCreate`] or [`CoreMidiError::EndpointCreate`] if CoreMIDI refuses.
    /// ```
    /// let midi = syrp_midi_coremidi::CoreMidiDeviceType::new();
    /// let print = |m: &syrp_midi::MidiMessage| println!("{m:?}");
    /// if let Ok(mut input) = midi.create_virtual_input("My synth", Box::new(print)) {
    ///     input.start()?;
    /// }
    /// # Ok::<(), syrp_device_api::DeviceError>(())
    /// ```
    #[doc(alias = "createNewDevice")]
    pub fn create_virtual_input(
        &self,
        name: &str,
        callback: Box<dyn MidiInputCallback>,
    ) -> Result<Box<dyn MidiInput>, CoreMidiError> {
        let client = self.client()?;
        let sink = Box::new((UmpDecoder::new(), callback));
        let receiver = Arc::new(Receiver::new(sink, Arc::clone(&self.shared)));
        let block = receive_block(Arc::clone(&receiver));
        let mut object = 0;
        // SAFETY: `object` is writable for the call. The block matches `MIDIReceiveBlock`, is
        // safe to run on any thread, and is retained by CoreMIDI, which copies it.
        let status = unsafe {
            MIDIDestinationCreateWithProtocol(
                client.client,
                &CFString::from_str(name),
                MIDIProtocolID::Protocol_1_0,
                NonNull::from(&mut object),
                RcBlock::as_ptr(&block),
            )
        };
        let endpoint = client.created(status, object, Direction::Output)?;
        Ok(Box::new(InputPort {
            endpoint,
            receiver,
            route: Route::Virtual(client),
        }))
    }

    /// Creates a MIDI output for other applications to receive from: a virtual source called
    /// `name`, which they see among their inputs. It disappears when dropped. CoreMIDI chooses
    /// its id, which differs each time.
    ///
    /// On iOS the app needs the audio background mode.
    ///
    /// # Errors
    /// [`CoreMidiError::ClientCreate`] or [`CoreMidiError::EndpointCreate`] if CoreMIDI refuses.
    /// ```
    /// let midi = syrp_midi_coremidi::CoreMidiDeviceType::new();
    /// if let Ok(mut output) = midi.create_virtual_output("My sequencer") {
    ///     output.send(&syrp_midi::MidiMessage::note_on(1, 60, 100)?)?;
    /// }
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[doc(alias = "createNewDevice")]
    pub fn create_virtual_output(&self, name: &str) -> Result<Box<dyn MidiOutput>, CoreMidiError> {
        let client = self.client()?;
        let mut object = 0;
        // SAFETY: `object` is writable for the call.
        let status = unsafe {
            MIDISourceCreateWithProtocol(
                client.client,
                &CFString::from_str(name),
                MIDIProtocolID::Protocol_1_0,
                NonNull::from(&mut object),
            )
        };
        let endpoint = client.created(status, object, Direction::Input)?;
        Ok(Box::new(OutputPort {
            endpoint,
            route: Route::Virtual(client),
            list: EventList::new(MIDIProtocolID::Protocol_1_0.0),
            shared: Arc::clone(&self.shared),
        }))
    }

    fn client(&self) -> Result<&'static Client, CoreMidiError> {
        let client = Client::get()?;
        let mut listening = lock(&self.listening);
        if !*listening {
            // Whatever exists already is not news to this listener.
            client.refresh();
            lock(&client.listeners).push(Arc::downgrade(&self.shared));
            *listening = true;
        }
        Ok(client)
    }

    fn list(&self, direction: Direction) -> Vec<DeviceInfo> {
        match self.client() {
            Ok(client) => client.list(direction),
            Err(error) => {
                self.shared.note(error);
                Vec::new()
            }
        }
    }

    fn find(
        &self,
        id: &DeviceId,
        direction: Direction,
    ) -> Result<(&'static Client, Endpoint), DeviceError> {
        let client = self.client().map_err(|e| self.shared.note(e))?;
        let endpoint = client.find(id, direction).ok_or(DeviceError::NotFound)?;
        Ok((client, endpoint))
    }
}

impl MidiDeviceType for CoreMidiDeviceType {
    fn name(&self) -> &str {
        "CoreMIDI"
    }

    fn inputs(&self) -> Vec<DeviceInfo> {
        self.list(Direction::Input)
    }

    fn outputs(&self) -> Vec<DeviceInfo> {
        self.list(Direction::Output)
    }

    fn open_input(
        &self,
        id: &DeviceId,
        callback: Box<dyn MidiInputCallback>,
    ) -> Result<Box<dyn MidiInput>, DeviceError> {
        let (client, endpoint) = self.find(id, Direction::Input)?;
        let sink = Box::new((UmpDecoder::new(), callback));
        let receiver = Receiver::new(sink, Arc::clone(&self.shared));
        let port = InputPort::open(client, endpoint, receiver, MIDIProtocolID::Protocol_1_0)
            .map_err(|e| self.shared.note(e))?;
        Ok(Box::new(port))
    }

    fn open_output(&self, id: &DeviceId) -> Result<Box<dyn MidiOutput>, DeviceError> {
        let (client, endpoint) = self.find(id, Direction::Output)?;
        let shared = Arc::clone(&self.shared);
        let port = OutputPort::open(client, endpoint, MIDIProtocolID::Protocol_1_0, shared)
            .map_err(|e| self.shared.note(e))?;
        Ok(Box::new(port))
    }

    fn set_change_notifier(&self, notifier: Option<DeviceChangeNotifier>) {
        let wanted = notifier.is_some();
        *lock(&self.shared.notifier) = notifier;
        // Without a client there are no notifications. If it cannot be created now, the next
        // call that needs one tries again and starts listening then.
        if wanted && let Err(error) = self.client() {
            self.shared.note(error);
        }
    }
}

/// What an input does with the words it receives.
trait Sink: Send {
    /// The input was started again: whatever was unfinished is stale.
    fn restart(&mut self);

    /// Handles one event packet, delivering only while `running` says so.
    fn receive(
        &mut self,
        words: &[u32],
        seconds: f64,
        running: &dyn Fn() -> bool,
    ) -> Result<(), CoreMidiError>;
}

impl Sink for (UmpDecoder, Box<dyn MidiInputCallback>) {
    fn restart(&mut self) {
        self.0.reset();
    }

    fn receive(
        &mut self,
        words: &[u32],
        seconds: f64,
        running: &dyn Fn() -> bool,
    ) -> Result<(), CoreMidiError> {
        self.0.feed(words, seconds, |message| {
            if running() {
                self.1.message(message);
            }
        })
    }
}

/// The receiving half of an input, shared with the block CoreMIDI calls.
struct Receiver {
    running: AtomicBool,
    /// Set by each start: the sink must forget what came before.
    restarted: AtomicBool,
    clock: HostClock,
    /// Locked only by CoreMIDI's receive thread, so it never waits.
    sink: Mutex<Box<dyn Sink>>,
    shared: Arc<Shared>,
}

impl Receiver {
    fn new(sink: Box<dyn Sink>, shared: Arc<Shared>) -> Self {
        Receiver {
            running: AtomicBool::new(false),
            restarted: AtomicBool::new(false),
            clock: HostClock::system(),
            sink: Mutex::new(sink),
            shared,
        }
    }

    fn start(&self) {
        self.restarted.store(true, Ordering::Release);
        self.running.store(true, Ordering::Release);
    }

    fn stop(&self) {
        self.running.store(false, Ordering::Release);
    }

    /// Delivers one event list.
    ///
    /// # Safety
    /// `list` must point to a complete event list that stays valid and unchanged for the call.
    unsafe fn receive(&self, list: NonNull<MIDIEventList>) {
        if !self.running.load(Ordering::Acquire) {
            return;
        }
        // A poisoned lock means the callback panicked before: it gets nothing more.
        let Ok(mut sink) = self.sink.lock() else {
            return;
        };
        if self.restarted.swap(false, Ordering::AcqRel) {
            sink.restart();
        }
        let running = || self.running.load(Ordering::Acquire);
        let mut result = Ok(());
        let packet = |time, words: &[u32]| {
            // Zero means "now" to CoreMIDI.
            let time = if time == 0 {
                mach_absolute_time()
            } else {
                time
            };
            let handled = sink.receive(words, self.clock.seconds(time), &running);
            result = result.and(handled);
        };
        // SAFETY: the caller guarantees a complete, unchanging list, and CoreMIDI's struct is
        // the layout `read_event_list` expects, with 4-byte alignment.
        unsafe { read_event_list(list.as_ptr().cast(), packet) };
        if let Err(error) = result {
            self.shared.note(error);
        }
    }
}

type ReceiveBlock = RcBlock<dyn Fn(NonNull<MIDIEventList>, *mut c_void)>;

fn receive_block(receiver: Arc<Receiver>) -> ReceiveBlock {
    /// The block runs on CoreMIDI's thread, so what it captures must be shareable.
    fn shareable<T: Send + Sync>(value: T) -> T {
        value
    }
    let receiver = shareable(receiver);
    RcBlock::new(move |list: NonNull<MIDIEventList>, _: *mut c_void| {
        // A panic must not unwind into CoreMIDI. The panic hook has reported it already.
        let _ = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: CoreMIDI passes a complete list that is valid until the block returns.
            unsafe { receiver.receive(list) }
        }));
    })
}

/// How an open port reaches CoreMIDI.
enum Route {
    /// A port connected to someone else's endpoint.
    Port(MIDIPortRef),
    /// The port is itself a virtual endpoint, owned by this client.
    Virtual(&'static Client),
    /// As `Virtual`, but someone else disposes of the endpoint.
    Owned,
}

impl Route {
    /// Disposes of the port, or of the virtual endpoint `object`. Called once, from drop.
    fn close(&self, object: MIDIEndpointRef) {
        match self {
            // SAFETY: takes no pointers; the caller owns the port and does not use it again. A
            // delivery already running keeps its receiver alive through the block.
            Route::Port(port) => unsafe {
                MIDIPortDispose(*port);
            },
            Route::Virtual(client) => {
                // SAFETY: as for a port.
                unsafe { MIDIEndpointDispose(object) };
                client.refresh();
            }
            Route::Owned => {}
        }
    }
}

struct InputPort {
    endpoint: Endpoint,
    receiver: Arc<Receiver>,
    route: Route,
}

impl InputPort {
    /// Opens a port on a source. CoreMIDI converts to `protocol` if the source has another.
    fn open(
        client: &Client,
        endpoint: Endpoint,
        receiver: Receiver,
        protocol: MIDIProtocolID,
    ) -> Result<Self, CoreMidiError> {
        let receiver = Arc::new(receiver);
        let block = receive_block(Arc::clone(&receiver));
        let mut port = 0;
        // SAFETY: `port` is writable for the call. The block matches `MIDIReceiveBlock`, is
        // safe to run on any thread, and is retained by CoreMIDI, which copies it.
        let status = unsafe {
            MIDIInputPortCreateWithProtocol(
                client.client,
                &CFString::from_static_str("Syrp input"),
                protocol,
                NonNull::from(&mut port),
                RcBlock::as_ptr(&block),
            )
        };
        check(status, |status| CoreMidiError::PortCreate { status })?;
        Ok(InputPort {
            endpoint,
            receiver,
            route: Route::Port(port),
        })
    }

    fn connect(&mut self) -> Result<(), CoreMidiError> {
        if self.endpoint.gone.load(Ordering::Acquire) {
            return Err(DeviceError::Disconnected.into());
        }
        if self.receiver.running.load(Ordering::Acquire) {
            return Ok(());
        }
        self.receiver.start();
        let Route::Port(port) = self.route else {
            return Ok(());
        };
        // SAFETY: a null connection context is allowed, and the block ignores it.
        let status = unsafe { MIDIPortConnectSource(port, self.endpoint.object, ptr::null_mut()) };
        check(status, |status| CoreMidiError::Connect { status })
            .inspect_err(|_| self.receiver.stop())
    }

    fn disconnect(&mut self) {
        if self.receiver.running.load(Ordering::Acquire) {
            self.receiver.stop();
            if let Route::Port(port) = self.route {
                // SAFETY: takes no pointers. It fails, harmlessly, if the source has gone.
                unsafe { MIDIPortDisconnectSource(port, self.endpoint.object) };
            }
        }
    }
}

impl MidiInput for InputPort {
    fn info(&self) -> &DeviceInfo {
        &self.endpoint.info
    }

    fn start(&mut self) -> Result<(), DeviceError> {
        self.connect().map_err(|e| self.receiver.shared.note(e))
    }

    fn stop(&mut self) {
        self.disconnect();
    }
}

impl Drop for InputPort {
    fn drop(&mut self) {
        self.receiver.stop();
        self.route.close(self.endpoint.object);
    }
}

struct OutputPort {
    endpoint: Endpoint,
    route: Route,
    list: EventList,
    shared: Arc<Shared>,
}

impl OutputPort {
    /// Opens a port on a destination, for lists in `protocol`.
    fn open(
        client: &Client,
        endpoint: Endpoint,
        protocol: MIDIProtocolID,
        shared: Arc<Shared>,
    ) -> Result<Self, CoreMidiError> {
        let mut port = 0;
        // SAFETY: `port` is writable for the call.
        let status = unsafe {
            MIDIOutputPortCreate(
                client.client,
                &CFString::from_static_str("Syrp output"),
                NonNull::from(&mut port),
            )
        };
        check(status, |status| CoreMidiError::PortCreate { status })?;
        Ok(OutputPort {
            endpoint,
            route: Route::Port(port),
            list: EventList::new(protocol.0),
            shared,
        })
    }

    /// The time to stamp messages sent now. A destination takes zero as "now"; a virtual
    /// source must give the real time.
    fn time(&self) -> Result<u64, CoreMidiError> {
        match self.route {
            _ if self.endpoint.gone.load(Ordering::Acquire) => {
                Err(DeviceError::Disconnected.into())
            }
            Route::Port(_) => Ok(0),
            Route::Virtual(_) | Route::Owned => Ok(mach_absolute_time()),
        }
    }

    fn send_packet(&mut self, packet: &UmpPacket) -> Result<(), CoreMidiError> {
        let time = self.time()?;
        self.list.clear();
        self.list.push(packet, time);
        self.flush()
    }

    fn send_message(&mut self, message: &MidiMessage) -> Result<(), CoreMidiError> {
        let time = self.time()?;
        let mut sent = Ok(());
        let encoded = encode_message(message, |packet| {
            // A full list goes out and the packet starts the next one.
            if sent.is_ok() && !self.list.push(&packet, time) {
                sent = self.flush();
                self.list.push(&packet, time);
            }
        });
        let result = encoded.and(sent).and_then(|()| self.flush());
        self.list.clear();
        result
    }

    /// Sends and clears the pending list.
    fn flush(&mut self) -> Result<(), CoreMidiError> {
        if self.list.is_empty() {
            return Ok(());
        }
        let list = self.list.as_ptr().cast::<MIDIEventList>();
        // SAFETY: `list` is a complete event list in the documented layout that outlives the
        // call, during which CoreMIDI only reads it.
        let status = unsafe {
            match self.route {
                Route::Port(port) => MIDISendEventList(port, self.endpoint.object, list),
                Route::Virtual(_) | Route::Owned => {
                    MIDIReceivedEventList(self.endpoint.object, list)
                }
            }
        };
        self.list.clear();
        check(status, |status| CoreMidiError::Send { status })
    }
}

impl MidiOutput for OutputPort {
    fn info(&self) -> &DeviceInfo {
        &self.endpoint.info
    }

    fn send(&mut self, message: &MidiMessage) -> Result<(), DeviceError> {
        self.send_message(message).map_err(|e| self.shared.note(e))
    }
}

impl Drop for OutputPort {
    fn drop(&mut self) {
        self.route.close(self.endpoint.object);
    }
}
