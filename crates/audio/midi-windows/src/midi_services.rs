// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The Windows MIDI Services driver and the public device type over it.

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::{Arc, Mutex, OnceLock};

use syrp_device_api::{
    DeviceChangeNotifier, DeviceError, DeviceId, DeviceInfo, MidiDeviceType, MidiInput,
    MidiInputCallback, MidiOutput,
};
use windows_core::{GUID, HRESULT, HSTRING, Interface, implement};
use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
use windows_sys::Win32::System::Com::CoIncrementMTAUsage;
use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;

use crate::backend::{Backend, lock};
use crate::driver::{ChangeSignal, Result};
use crate::endpoints::Endpoint;
use crate::midi2::*;
use crate::services::{
    Connection, MidiService, RESCAN_DELAYS, ServicePorts, WordSink, program_name,
};
use crate::ump_ports::{UmpInput, UmpInputCallback, UmpOutput, VirtualUmpEndpoint};
use crate::{
    UmpDirection, UmpEndpointDetails, UmpEndpointInfo, UmpFunctionBlock, WindowsMidiError,
};

mod details;
mod virtual_device;

windows_link::link!("combase.dll" "system" fn RoGetActivationFactory(class: *mut c_void, iid: *const GUID, factory: *mut *mut c_void) -> HRESULT);

/// Windows 11 25H2. Microsoft supports the API from this build on, and asks callers to check
/// the number, as earlier builds may have a copy of it.
const FIRST_BUILD: u32 = 26200;
/// Every endpoint meant for apps: not the diagnostic ones, nor the app's side of its own
/// virtual devices.
const STANDARD_ENDPOINTS: u32 = 0x3;
const SORT_BY_NAME: i32 = 1;

const E_FAIL: HRESULT = HRESULT(0x8000_4005_u32.cast_signed());
const E_POINTER: HRESULT = HRESULT(0x8000_4003_u32.cast_signed());

/// MIDI 1.0 ports through Windows MIDI Services, the MIDI API of Windows 11 25H2 and later.
///
/// **Prefer this type to [`WinMmDeviceType`](crate::WinMmDeviceType) when
/// [`is_available`](Self::is_available) returns true.** Several apps can then share a port,
/// callbacks may send, and timestamps have the full resolution of the performance counter. Do
/// not show the ports of both types together: most devices appear in each, with different ids.
///
/// - A port is one group of an endpoint, in one direction. Its id has the endpoint's own id,
///   which survives reboots, and its name reads `Synth (Group 1, Keys)`.
/// - Without the service there are no ports, and opening one fails. It is looked for again each
///   time, so an app need not restart once it is there.
/// - The first use may start the service, which can take seconds. Do that away from the message
///   thread, for example with `is_available`.
/// - Input callbacks run on a thread of the service, one at a time for each endpoint. They may
///   send, but must not drop their own port.
/// - MIDI 2.0 channel messages are not converted for these ports.
/// ```
/// use syrp_device_api::MidiDeviceType;
/// use syrp_midi_windows::{MidiServicesDeviceType, WinMmDeviceType};
/// let services = MidiServicesDeviceType::new();
/// let midi: Box<dyn MidiDeviceType> = if services.is_available() {
///     Box::new(services)
/// } else {
///     Box::new(WinMmDeviceType::new())
/// };
/// println!("{}: {:?}", midi.name(), midi.inputs());
/// ```
#[doc(alias = "MidiInput")]
#[doc(alias = "MidiOutput")]
pub struct MidiServicesDeviceType {
    service: Arc<Service>,
    ports: Arc<ServicePorts>,
    backend: Backend,
}

impl MidiServicesDeviceType {
    /// The Windows MIDI Services backend. The service is not used until it is needed.
    /// ```
    /// use syrp_device_api::MidiDeviceType;
    /// let midi = syrp_midi_windows::MidiServicesDeviceType::new();
    /// assert_eq!(midi.name(), "Windows MIDI Services");
    /// ```
    #[must_use]
    pub fn new() -> Self {
        let service = Arc::new(Service::default());
        let ports = ServicePorts::new(Arc::clone(&service) as Arc<dyn MidiService>);
        let ports = Arc::new(ports);
        MidiServicesDeviceType {
            service,
            backend: Backend::new(Box::new(Arc::clone(&ports)), &RESCAN_DELAYS),
            ports,
        }
    }

    /// Whether Windows MIDI Services can be used here, starting it if need be.
    /// ```
    /// use syrp_device_api::MidiDeviceType;
    /// let midi = syrp_midi_windows::MidiServicesDeviceType::new();
    /// if !midi.is_available() {
    ///     assert!(midi.inputs().is_empty());
    /// }
    /// ```
    #[must_use]
    pub fn is_available(&self) -> bool {
        self.availability().is_ok()
    }

    /// Like [`is_available`](Self::is_available), with the reason as a coded error.
    ///
    /// # Errors
    /// [`WindowsMidiError::ServicesUnavailable`] if Windows is older than 11 25H2, or the
    /// service is missing, switched off or in legacy mode.
    /// ```
    /// use syrp_midi_windows::{MidiServicesDeviceType, WindowsMidiError};
    /// if let Err(e) = MidiServicesDeviceType::new().availability() {
    ///     assert_eq!(e, WindowsMidiError::ServicesUnavailable);
    /// }
    /// ```
    pub fn availability(&self) -> std::result::Result<(), WindowsMidiError> {
        self.service.check()
    }

    /// The last failure of this device type or an output it opened, with the Windows error
    /// code that [`DeviceError`] cannot carry. It is not cleared by later successes.
    /// ```
    /// use syrp_device_api::{DeviceId, MidiDeviceType};
    /// let midi = syrp_midi_windows::MidiServicesDeviceType::new();
    /// assert!(midi.open_output(&DeviceId::new("nothing")).is_err());
    /// assert!(midi.last_error().is_some());
    /// ```
    #[must_use]
    pub fn last_error(&self) -> Option<WindowsMidiError> {
        self.backend.last_error()
    }
}

/// MIDI 2.0 and virtual ports.
impl MidiServicesDeviceType {
    /// The UMP endpoints present now. Every device of the service is one, MIDI 1.0 devices too.
    ///
    /// The service's own diagnostic endpoints are left out. They can be opened like any other,
    /// by the id `wms-ump:` followed by the id Windows gives them.
    /// ```
    /// for endpoint in syrp_midi_windows::MidiServicesDeviceType::new().ump_endpoints() {
    ///     println!("{} {:?}", endpoint.name(), endpoint.protocol());
    /// }
    /// ```
    #[must_use]
    pub fn ump_endpoints(&self) -> Vec<UmpEndpointInfo> {
        self.ports.ump_endpoints()
    }

    /// Opens a UMP endpoint, stopped, to receive its packets unchanged.
    ///
    /// # Errors
    /// [`WindowsMidiError::PortNotFound`] if no endpoint has `id`,
    /// [`WindowsMidiError::ServicesUnavailable`], or [`WindowsMidiError::System`].
    /// ```
    /// # use syrp_device_api::DeviceId;
    /// let midi = syrp_midi_windows::MidiServicesDeviceType::new();
    /// assert!(midi.open_ump_input(&DeviceId::new("none"), Box::new(|_, _| {})).is_err());
    /// ```
    pub fn open_ump_input(
        &self,
        id: &DeviceId,
        callback: Box<UmpInputCallback>,
    ) -> std::result::Result<UmpInput, WindowsMidiError> {
        let removed = self.backend.track(id);
        self.ports.open_ump_input(id, callback, removed)
    }

    /// Opens a UMP endpoint to send packets to it unchanged.
    ///
    /// # Errors
    /// As for [`open_ump_input`](Self::open_ump_input).
    /// ```
    /// # use syrp_device_api::DeviceId;
    /// let midi = syrp_midi_windows::MidiServicesDeviceType::new();
    /// assert!(midi.open_ump_output(&DeviceId::new("none")).is_err());
    /// ```
    pub fn open_ump_output(
        &self,
        id: &DeviceId,
    ) -> std::result::Result<UmpOutput, WindowsMidiError> {
        self.ports.open_ump_output(id, self.backend.track(id))
    }

    /// Creates a UMP endpoint called `name` that other programs can send to and receive from,
    /// and that describes itself with `details`. What they send goes to `callback`, from now
    /// until the endpoint is dropped. Programs that use older MIDI APIs see a port for each
    /// group of its active function blocks, so give it at least one.
    ///
    /// This can take a few seconds, so call it away from the message thread. Set a
    /// [product instance id](UmpEndpointDetails::with_product_instance_id) that is the
    /// same on every run.
    ///
    /// # Errors
    /// - [`WindowsMidiError::ServicesUnavailable`] or [`WindowsMidiError::VirtualUnsupported`]
    ///   if Windows cannot do this.
    /// - [`WindowsMidiError::InvalidUmpDetails`] if `name` or `details` break a limit.
    /// - [`WindowsMidiError::VirtualRefused`] or [`WindowsMidiError::System`] if Windows refuses.
    /// ```
    /// use syrp_midi_windows::{MidiServicesDeviceType, UmpEndpointDetails, UmpFunctionBlock};
    /// let details = UmpEndpointDetails::new()
    ///     .with_product_instance_id("syrp-doc-example")
    ///     .with_function_block(UmpFunctionBlock::new("Main", 0, 1));
    /// let midi = MidiServicesDeviceType::new();
    /// let print = Box::new(|packet: &syrp_midi::UmpPacket, _: f64| println!("{packet:?}"));
    /// match midi.create_virtual_ump_endpoint("My synth", &details, print) {
    ///     Ok(endpoint) => println!("created {}", endpoint.info().id()),
    ///     Err(error) => println!("{error}"),
    /// }
    /// ```
    pub fn create_virtual_ump_endpoint(
        &self,
        name: &str,
        details: &UmpEndpointDetails,
        callback: Box<UmpInputCallback>,
    ) -> std::result::Result<VirtualUmpEndpoint, WindowsMidiError> {
        let ports = &self.ports;
        ports.create_virtual_ump_endpoint(name, details, callback)
    }

    /// Creates a MIDI input for other programs to send to, stopped. They see an output called
    /// `name`, whose id is the one in the input's `info`. Dropping the input removes it.
    ///
    /// # Errors
    /// As for [`create_virtual_ump_endpoint`](Self::create_virtual_ump_endpoint).
    /// ```
    /// let midi = syrp_midi_windows::MidiServicesDeviceType::new();
    /// let print = |message: &syrp_midi::MidiMessage| println!("{message:?}");
    /// if let Ok(mut input) = midi.create_virtual_input("My synth", Box::new(print)) {
    ///     input.start().unwrap();
    /// }
    /// ```
    pub fn create_virtual_input(
        &self,
        name: &str,
        callback: Box<dyn MidiInputCallback>,
    ) -> std::result::Result<Box<dyn MidiInput>, WindowsMidiError> {
        self.ports.create_virtual_input(name, callback)
    }

    /// Creates a MIDI output for other programs to receive from. They see an input called
    /// `name`, whose id is the one in the output's `info`. Dropping the output removes it.
    ///
    /// # Errors
    /// As for [`create_virtual_ump_endpoint`](Self::create_virtual_ump_endpoint).
    /// ```
    /// let midi = syrp_midi_windows::MidiServicesDeviceType::new();
    /// if let Ok(mut output) = midi.create_virtual_output("My sequencer") {
    ///     output.send(&syrp_midi::MidiMessage::note_on(1, 60, 100).unwrap()).unwrap();
    /// }
    /// ```
    pub fn create_virtual_output(
        &self,
        name: &str,
    ) -> std::result::Result<Box<dyn MidiOutput>, WindowsMidiError> {
        let (info, sender) = self.ports.create_virtual_output(name)?;
        Ok(self.backend.output(info, sender, Arc::default()))
    }
}

impl Default for MidiServicesDeviceType {
    fn default() -> Self {
        Self::new()
    }
}

impl MidiDeviceType for MidiServicesDeviceType {
    fn name(&self) -> &str {
        self.backend.name()
    }

    fn inputs(&self) -> Vec<DeviceInfo> {
        self.backend.inputs()
    }

    fn outputs(&self) -> Vec<DeviceInfo> {
        self.backend.outputs()
    }

    fn open_input(
        &self,
        id: &DeviceId,
        callback: Box<dyn MidiInputCallback>,
    ) -> std::result::Result<Box<dyn MidiInput>, DeviceError> {
        self.backend.open_input(id, callback)
    }

    fn open_output(&self, id: &DeviceId) -> std::result::Result<Box<dyn MidiOutput>, DeviceError> {
        self.backend.open_output(id)
    }

    fn set_change_notifier(&self, notifier: Option<DeviceChangeNotifier>) {
        self.backend.set_change_notifier(notifier);
    }
}

fn ok(call: &'static str, result: HRESULT) -> Result<()> {
    if result.is_ok() {
        Ok(())
    } else {
        let hresult = result.0;
        Err(WindowsMidiError::System { call, hresult })
    }
}

/// The value a call writes through its out parameter.
fn out<T: Default>(call: &'static str, f: impl FnOnce(*mut T) -> HRESULT) -> Result<T> {
    let mut value = T::default();
    ok(call, f(&raw mut value))?;
    Ok(value)
}

/// The object a call returns. The API reports most failures by returning none.
fn object<T>(call: &'static str, f: impl FnOnce(*mut Option<T>) -> HRESULT) -> Result<T> {
    let hresult = E_POINTER.0;
    out(call, f)?.ok_or(WindowsMidiError::System { call, hresult })
}

/// A string as the borrowed handle that calls take.
fn handle(s: &HSTRING) -> *mut c_void {
    // SAFETY: an `HSTRING` is one pointer. The copy is used only while `s` lives.
    unsafe { std::mem::transmute_copy(s) }
}

/// An object that any thread may use.
struct Agile<T>(T);

// SAFETY: `Agile::new` checks that the object declares itself agile, which means that any
// thread may call and release it directly.
unsafe impl<T> Send for Agile<T> {}
// SAFETY: as above.
unsafe impl<T> Sync for Agile<T> {}

impl<T: Interface> Agile<T> {
    fn new(object: T) -> Result<Self> {
        match object.cast::<IAgileObject>() {
            Ok(_) => Ok(Agile(object)),
            Err(e) => Err(WindowsMidiError::System {
                call: "QueryInterface(IAgileObject)",
                hresult: e.code().0,
            }),
        }
    }
}

fn windows_build() -> u32 {
    let mut version = OSVERSIONINFOW {
        #[allow(clippy::cast_possible_truncation)]
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: `version` is writable and has its own size set.
    let status = unsafe { RtlGetVersion(&raw mut version) };
    if status == 0 {
        version.dwBuildNumber
    } else {
        0
    }
}

/// Lets every thread of the process call COM objects, whether or not the host set it up.
fn join_apartment() {
    static JOINED: OnceLock<()> = OnceLock::new();
    JOINED.get_or_init(|| {
        let mut cookie = null_mut();
        // SAFETY: `cookie` is writable. It is never given back, so the apartment outlives every
        // object made here. A failure shows in the calls that follow.
        unsafe { CoIncrementMTAUsage(&raw mut cookie) };
    });
}

/// The interface `T` of the static members of a class in `Windows.Devices.Midi2`.
fn statics<T: Interface>(class: &str) -> Result<Agile<T>> {
    let name = HSTRING::from(format!("Windows.Devices.Midi2.{class}"));
    let factory = object("RoGetActivationFactory", |factory: *mut Option<T>| {
        // SAFETY: `name` lives through the call. An `Option` of an interface is a nullable
        // pointer to it, and the call writes one of the type that `T::IID` names.
        unsafe { RoGetActivationFactory(handle(&name), &T::IID, factory.cast()) }
    })?;
    Agile::new(factory)
}

/// The API, once it is known to work.
struct Api {
    sessions: Agile<IMidiSessionStatics>,
    endpoints: Agile<IMidiEndpointDeviceInformationStatics>,
    watchers: Agile<IMidiEndpointDeviceWatcherStatics>,
    /// The timestamp that means "now".
    send_now: u64,
    ticks_per_second: f64,
}

impl Api {
    fn load() -> Result<Self> {
        if windows_build() < FIRST_BUILD {
            return Err(WindowsMidiError::ServicesUnavailable);
        }
        join_apartment();
        let unavailable = |_| WindowsMidiError::ServicesUnavailable;
        let api = statics::<IMidiApiStatics>("MidiApi").map_err(unavailable)?;
        let running = out("MidiApi.EnsureServiceAvailable", |b| {
            // SAFETY: `b` is writable.
            unsafe { api.0.EnsureServiceAvailable(b) }
        });
        if !running.map_err(unavailable)? {
            return Err(WindowsMidiError::ServicesUnavailable);
        }
        let clock = statics::<IMidiClockStatics>("MidiClock")?;
        let send_now = out("MidiClock.TimestampConstantSendImmediately", |t| {
            // SAFETY: `t` is writable.
            unsafe { clock.0.get_TimestampConstantSendImmediately(t) }
        })?;
        let frequency: u64 = out("MidiClock.TimestampFrequency", |t| {
            // SAFETY: `t` is writable.
            unsafe { clock.0.get_TimestampFrequency(t) }
        })?;
        #[allow(clippy::cast_precision_loss)] // about ten million
        let ticks_per_second = frequency.max(1) as f64;
        Ok(Api {
            sessions: statics("MidiSession")?,
            endpoints: statics("Enumeration.MidiEndpointDeviceInformation")?,
            watchers: statics("Enumeration.MidiEndpointDeviceWatcher")?,
            send_now,
            ticks_per_second,
        })
    }
}

/// The app's connection to the service, shared by everything a device type opens.
struct Session(Agile<IMidiSession>);

impl Drop for Session {
    fn drop(&mut self) {
        if let Ok(session) = self.0.0.cast::<IClosable>() {
            // SAFETY: nothing uses the session after this, as connections keep it alive.
            let _ = unsafe { session.Close() };
        }
    }
}

#[derive(Default)]
struct Service {
    api: Mutex<Option<Arc<Api>>>,
    session: Mutex<Option<Arc<Session>>>,
}

impl Service {
    /// The API. A failure is not kept, so the next call looks again.
    fn api(&self) -> Result<Arc<Api>> {
        let mut api = lock(&self.api);
        if let Some(api) = &*api {
            return Ok(Arc::clone(api));
        }
        Ok(Arc::clone(api.insert(Arc::new(Api::load()?))))
    }

    fn session(&self, api: &Api) -> Result<Arc<Session>> {
        let mut session = lock(&self.session);
        if let Some(session) = &*session {
            return Ok(Arc::clone(session));
        }
        // Windows shows the name to the user, so use the program's.
        let name = HSTRING::from(program_name());
        let new = object("MidiSession.Create", |s| {
            // SAFETY: `name` lives through the call and `s` is writable.
            unsafe { api.sessions.0.Create(handle(&name), s) }
        })?;
        let new = Arc::new(Session(Agile::new(new)?));
        Ok(Arc::clone(session.insert(new)))
    }
}

impl MidiService for Service {
    fn check(&self) -> Result<()> {
        self.api().map(drop)
    }

    fn endpoints(&self) -> Result<Vec<Endpoint>> {
        let api = self.api()?;
        let found = object("MidiEndpointDeviceInformation.FindAll", |f| {
            // SAFETY: `f` is writable.
            unsafe {
                let endpoints = &api.endpoints.0;
                endpoints.FindAllFiltered(SORT_BY_NAME, STANDARD_ENDPOINTS, f)
            }
        })?;
        // An endpoint that goes away while it is read is left out.
        let endpoints = items(&found)?;
        Ok(endpoints.iter().filter_map(|e| endpoint(e).ok()).collect())
    }

    fn endpoint(&self, id: &str) -> Result<Endpoint> {
        let api = self.api()?;
        let id = HSTRING::from(id);
        let found = out("MidiEndpointDeviceInformation.Create", |i| {
            // SAFETY: `id` lives through the call and `i` is writable.
            unsafe { api.endpoints.0.CreateFromEndpointDeviceId(handle(&id), i) }
        })?;
        endpoint(&found.ok_or(WindowsMidiError::PortNotFound)?)
    }

    fn connect(&self, endpoint: &str, sink: Arc<WordSink>) -> Result<Box<dyn Connection>> {
        let api = self.api()?;
        let session = self.session(&api)?;
        let id = HSTRING::from(endpoint);
        let (connection, open) = OpenConnection::create(&api, session, &id)?;
        let callback: IMidiEndpointConnectionMessagesReceivedCallback = Receiver {
            sink,
            ticks_per_second: api.ticks_per_second,
        }
        .into();
        // SAFETY: `callback` is a live object, and the connection takes its own reference. It is
        // set before `Open`, as the API demands.
        let set = unsafe { open.raw.0.SetMessagesReceivedCallback(callback.as_raw()) };
        ok("SetMessagesReceivedCallback", set)?;
        OpenConnection::open(&connection)?;
        Ok(Box::new(open))
    }

    fn create_virtual(
        &self,
        name: &str,
        details: &UmpEndpointDetails,
        sink: Arc<WordSink>,
    ) -> Result<(String, Box<dyn Connection>)> {
        let api = self.api()?;
        let session = self.session(&api)?;
        virtual_device::create(&api, session, name, details, sink)
    }

    fn watch(&self, signal: ChangeSignal) -> Result<Box<dyn Send>> {
        let api = self.api()?;
        let watcher = object("MidiEndpointDeviceWatcher.Create", |w| {
            // SAFETY: `w` is writable.
            unsafe { api.watchers.0.CreateFiltered(STANDARD_ENDPOINTS, w) }
        })?;
        let signal = Arc::new(Mutex::new(Some(signal)));
        let mut watch = Watch {
            watcher: Agile::new(watcher)?,
            signal: Arc::clone(&signal),
            tokens: [None; 3],
        };
        let w = &watch.watcher.0;
        let added: IAddedHandler = Changed(signal).into();
        let removed: IRemovedHandler = query(&added)?;
        let updated: IUpdatedHandler = query(&added)?;
        // SAFETY: in each, the handler is a live object of the event's own type, the watcher
        // takes its own reference, and `t` is writable.
        let tokens = unsafe {
            [
                out("add_Added", |t| w.add_Added(added.as_raw(), t)),
                out("add_Removed", |t| w.add_Removed(removed.as_raw(), t)),
                out("add_Updated", |t| w.add_Updated(updated.as_raw(), t)),
            ]
        };
        watch.tokens = tokens.map(std::result::Result::ok);
        for token in tokens {
            token?;
        }
        // SAFETY: no preconditions.
        let started = unsafe { watch.watcher.0.Start() };
        ok("MidiEndpointDeviceWatcher.Start", started)?;
        Ok(Box::new(watch))
    }
}

fn query<T: Interface>(object: &impl Interface) -> Result<T> {
    object.cast().map_err(|e| WindowsMidiError::System {
        call: "QueryInterface",
        hresult: e.code().0,
    })
}

/// The objects in a list, as the interface `T` of their class.
fn items<T: Interface>(list: &IVectorView) -> Result<Vec<T>> {
    let count = out("IVectorView.Size", |n| {
        // SAFETY: `n` is writable.
        unsafe { list.get_Size(n) }
    })?;
    (0..count)
        .map(|i| {
            let item = object("IVectorView.GetAt", |item: *mut Option<IWinRt>| {
                // SAFETY: `item` is writable and takes one nullable object pointer.
                unsafe { list.GetAt(i, item.cast()) }
            })?;
            query(&item)
        })
        .collect()
}

fn endpoint(info: &IMidiEndpointDeviceInformation) -> Result<Endpoint> {
    // SAFETY: every out parameter is writable, here and in the two functions below.
    unsafe {
        let id: HSTRING = out("EndpointDeviceId", |s| info.get_EndpointDeviceId(s))?;
        let name: HSTRING = out("Name", |s| info.get_Name(s))?;
        let (protocol, details) = details::details(info)?;
        let terminal = object("GetGroupTerminalBlocks", |b| info.GetGroupTerminalBlocks(b))?;
        Ok(Endpoint {
            id: id.to_string_lossy(),
            name: name.to_string_lossy(),
            protocol,
            details,
            terminal_blocks: items(&terminal)?
                .iter()
                .map(terminal_block)
                .collect::<Result<_>>()?,
        })
    }
}

fn function_block(block: &IMidiFunctionBlock) -> Result<UmpFunctionBlock> {
    // SAFETY: as in `endpoint`.
    unsafe {
        let name: HSTRING = out("Name", |s| block.get_Name(s))?;
        let group = object("FirstGroup", |g| block.get_FirstGroup(g))?;
        let first = out("Index", |i| group.get_Index(i))?;
        let count = out("GroupCount", |n| block.get_GroupCount(n))?;
        let direction = match out("Direction", |d| block.get_Direction(d))? {
            1 => UmpDirection::Input,
            2 => UmpDirection::Output,
            3 => UmpDirection::Bidirectional,
            _ => UmpDirection::Unknown,
        };
        let active = out("IsActive", |b| block.get_IsActive(b))?;
        Ok(UmpFunctionBlock::new(name.to_string_lossy(), first, count)
            .with_direction(direction)
            .with_active(active))
    }
}

fn terminal_block(block: &IMidiGroupTerminalBlock) -> Result<UmpFunctionBlock> {
    // SAFETY: as in `endpoint`.
    unsafe {
        let name: HSTRING = out("Name", |s| block.get_Name(s))?;
        let group = object("FirstGroup", |g| block.get_FirstGroup(g))?;
        let first = out("Index", |i| group.get_Index(i))?;
        let count = out("GroupCount", |n| block.get_GroupCount(n))?;
        let direction = match out("Direction", |d| block.get_Direction(d))? {
            0 => UmpDirection::Bidirectional,
            1 => UmpDirection::Input,
            2 => UmpDirection::Output,
            _ => UmpDirection::Unknown,
        };
        Ok(UmpFunctionBlock::new(name.to_string_lossy(), first, count).with_direction(direction))
    }
}

struct OpenConnection {
    raw: Agile<IMidiEndpointConnectionRaw>,
    id: GUID,
    session: Arc<Session>,
    send_now: u64,
}

impl OpenConnection {
    /// A connection to the endpoint `id`, not open yet. Dropping the second value undoes it.
    fn create(
        api: &Api,
        session: Arc<Session>,
        id: &HSTRING,
    ) -> Result<(IMidiEndpointConnection, Self)> {
        let connection = object("MidiSession.CreateEndpointConnection", |c| {
            // SAFETY: `id` lives through the call and `c` is writable.
            unsafe { session.0.0.CreateEndpointConnection(handle(id), c) }
        })?;
        let source: IMidiEndpointConnectionSource = query(&connection)?;
        let id = out("MidiEndpointConnection.ConnectionId", |id| {
            // SAFETY: `id` is writable.
            unsafe { source.get_ConnectionId(id) }
        })?;
        let open = OpenConnection {
            raw: Agile::new(query(&connection)?)?,
            id,
            session,
            send_now: api.send_now,
        };
        Ok((connection, open))
    }

    fn open(connection: &IMidiEndpointConnection) -> Result<()> {
        let call = "MidiEndpointConnection.Open";
        // SAFETY: `b` is writable.
        if out(call, |b| unsafe { connection.Open(b) })? {
            Ok(())
        } else {
            ok(call, E_FAIL)
        }
    }
}

impl Connection for OpenConnection {
    fn max_words(&self) -> usize {
        // SAFETY: no preconditions.
        unsafe { self.raw.0.GetSupportedMaxMidiWordsPerTransmission() as usize }
    }

    fn send(&self, words: &[u32]) -> Result<()> {
        #[allow(clippy::cast_possible_truncation)] // at most `max_words`
        let count = words.len() as u32;
        // SAFETY: `words` is readable for `count` words. The caller passes whole packets.
        let sent = unsafe {
            let raw = &self.raw.0;
            raw.SendMidiMessagesRaw(self.send_now, count, words.as_ptr())
        };
        ok("SendMidiMessagesRaw", sent)
    }
}

impl Drop for OpenConnection {
    fn drop(&mut self) {
        // SAFETY: no preconditions. The connection is not used after this.
        unsafe {
            let _ = self.raw.0.RemoveMessagesReceivedCallback();
            let _ = self.session.0.0.DisconnectEndpointConnection(self.id);
        }
    }
}

/// Passes packets on, for the callbacks that Windows calls.
fn deliver(sink: &Arc<WordSink>, words: &[u32], ticks: u64, ticks_per_second: f64) {
    #[allow(clippy::cast_precision_loss)] // exact for 28 years of ticks
    let seconds = ticks as f64 / ticks_per_second;
    // A panic must not cross into the service. A callback that panicked is not called again.
    let deliver = std::panic::AssertUnwindSafe(|| sink(words, seconds));
    let _ = std::panic::catch_unwind(deliver);
}

/// What a connection calls with the packets it receives.
#[implement(IMidiEndpointConnectionMessagesReceivedCallback)]
struct Receiver {
    sink: Arc<WordSink>,
    ticks_per_second: f64,
}

impl IMidiEndpointConnectionMessagesReceivedCallback_Impl for Receiver_Impl {
    unsafe fn MessagesReceived(
        &self,
        _session: GUID,
        _connection: GUID,
        timestamp: u64,
        word_count: u32,
        words: *const u32,
    ) -> HRESULT {
        if words.is_null() {
            return E_POINTER;
        }
        // SAFETY: the service lends `word_count` words at `words` for the length of the call.
        let words = unsafe { std::slice::from_raw_parts(words, word_count as usize) };
        deliver(&self.sink, words, timestamp, self.ticks_per_second);
        HRESULT(0)
    }
}

struct Watch {
    watcher: Agile<IMidiEndpointDeviceWatcher>,
    signal: Arc<Mutex<Option<ChangeSignal>>>,
    tokens: [Option<i64>; 3],
}

impl Drop for Watch {
    fn drop(&mut self) {
        let w = &self.watcher.0;
        let [added, removed, updated] = self.tokens;
        // SAFETY: the tokens came from the same events of this watcher.
        unsafe {
            let _ = w.Stop();
            let _ = added.map(|t| w.remove_Added(t));
            let _ = removed.map(|t| w.remove_Removed(t));
            let _ = updated.map(|t| w.remove_Updated(t));
        }
        // The watching thread ends once this is gone, even if Windows keeps a handler a while.
        *lock(&self.signal) = None;
    }
}

/// Handles all three events of a watcher by asking for a rescan.
#[implement(IAddedHandler, IRemovedHandler, IUpdatedHandler)]
struct Changed(Arc<Mutex<Option<ChangeSignal>>>);

impl Changed {
    fn signal(&self) -> HRESULT {
        if let Some(signal) = &*lock(&self.0) {
            signal();
        }
        HRESULT(0)
    }
}

impl IAddedHandler_Impl for Changed_Impl {
    unsafe fn Invoke(&self, _watcher: *mut c_void, _args: *mut c_void) -> HRESULT {
        self.signal()
    }
}

impl IRemovedHandler_Impl for Changed_Impl {
    unsafe fn Invoke(&self, _watcher: *mut c_void, _args: *mut c_void) -> HRESULT {
        self.signal()
    }
}

impl IUpdatedHandler_Impl for Changed_Impl {
    unsafe fn Invoke(&self, _watcher: *mut c_void, _args: *mut c_void) -> HRESULT {
        self.signal()
    }
}

#[cfg(test)]
#[path = "tests/midi_services.rs"]
mod tests;
