//! `JackDeviceType`: the clients of one JACK server, listed as audio devices.

use std::fmt;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::thread::{JoinHandle, Thread};
use std::time::Duration;

use syrp_device_api::{
    AudioDevice, AudioDeviceType, ChannelMask, DeviceChange, DeviceChangeNotifier, DeviceError,
    DeviceId, DeviceInfo,
};

use crate::engine::Engine;
use crate::server::{ClientEvents, JackClient, JackServer, lock};
use crate::{JackDevice, JackError, JackPort, PortDirection};

const ID_PREFIX: &str = "jack:";
/// How often the monitor looks for a server while a notifier is installed and none runs.
const SERVER_POLL: Duration = Duration::from_secs(2);

fn device_id(client: &str) -> DeviceId {
    DeviceId::new(format!("{ID_PREFIX}{client}"))
}

/// How a [`JackDeviceType`] reaches its server and names its clients.
/// ```
/// use syrp_audio_jack::JackOptions;
/// let o = JackOptions::new().with_client_name("My Synth").with_auto_connect(false);
/// assert_eq!((o.client_name(), o.server_name(), o.auto_connect()), ("My Synth", None, false));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JackOptions {
    client_name: String,
    server_name: Option<String>,
    auto_connect: bool,
}

impl JackOptions {
    /// Client name `Syrp`, JACK's default server, automatic connections.
    /// ```
    /// assert!(syrp_audio_jack::JackOptions::new().auto_connect());
    /// ```
    #[must_use]
    pub fn new() -> Self {
        JackOptions {
            client_name: "Syrp".to_owned(),
            server_name: None,
            auto_connect: true,
        }
    }

    /// The name other JACK applications see. The server appends a suffix if it is taken.
    /// ```
    /// let o = syrp_audio_jack::JackOptions::new().with_client_name("Synth");
    /// assert_eq!(o.client_name(), "Synth");
    /// ```
    #[must_use]
    pub fn with_client_name(mut self, name: impl Into<String>) -> Self {
        self.client_name = name.into();
        self
    }

    /// Uses the server started with this name (`jackd -n`) instead of the default one. A process
    /// can use one server at a time: libjack's state is process-wide.
    /// ```
    /// let o = syrp_audio_jack::JackOptions::new().with_server_name("studio");
    /// assert_eq!(o.server_name(), Some("studio"));
    /// ```
    #[must_use]
    pub fn with_server_name(mut self, name: impl Into<String>) -> Self {
        self.server_name = Some(name.into());
        self
    }

    /// Whether opening a device connects its ports to the device's ports. Turn it off for
    /// applications that route themselves.
    /// ```
    /// assert!(!syrp_audio_jack::JackOptions::new().with_auto_connect(false).auto_connect());
    /// ```
    #[must_use]
    pub fn with_auto_connect(mut self, on: bool) -> Self {
        self.auto_connect = on;
        self
    }

    /// The requested client name.
    /// ```
    /// assert_eq!(syrp_audio_jack::JackOptions::new().client_name(), "Syrp");
    /// ```
    #[must_use]
    pub fn client_name(&self) -> &str {
        &self.client_name
    }

    /// The server's name, or `None` for JACK's default server.
    /// ```
    /// assert_eq!(syrp_audio_jack::JackOptions::new().server_name(), None);
    /// ```
    #[must_use]
    pub fn server_name(&self) -> Option<&str> {
        self.server_name.as_deref()
    }

    /// Whether ports connect automatically.
    /// ```
    /// assert!(syrp_audio_jack::JackOptions::new().auto_connect());
    /// ```
    #[must_use]
    pub fn auto_connect(&self) -> bool {
        self.auto_connect
    }
}

impl Default for JackOptions {
    fn default() -> Self {
        Self::new()
    }
}

/// The monitor thread's mailbox: flags and a wake-up, usable from JACK's threads.
#[derive(Default)]
pub(crate) struct Signal {
    flags: AtomicU8,
    thread: OnceLock<Thread>,
}

impl Signal {
    pub(crate) const LOST: u8 = 1;
    const QUIT: u8 = 2;
    const CHANGED: u8 = 4;

    /// Raises `flag` and wakes the monitor. No allocation and no lock.
    pub(crate) fn raise(&self, flag: u8) {
        self.flags.fetch_or(flag, Ordering::AcqRel);
        if let Some(t) = self.thread.get() {
            t.unpark();
        }
    }
}

/// The events of the control client, which has no ports, so its cycles do nothing.
struct ControlEvents {
    alive: AtomicBool,
    signal: Arc<Signal>,
}

impl ClientEvents for ControlEvents {
    fn graph_changed(&self) {
        self.signal.raise(Signal::CHANGED);
    }

    fn shutdown(&self) {
        self.alive.store(false, Ordering::Release);
        self.signal.raise(Signal::CHANGED);
    }
}

/// The installed notifier and the device names it was last told about, default first.
struct Watcher {
    notifier: DeviceChangeNotifier,
    known: Vec<String>,
}

impl Watcher {
    /// Tells the notifier how `names` differs from the last list.
    fn update(&mut self, names: Vec<String>) {
        for gone in self.known.iter().filter(|n| !names.contains(n)) {
            self.notifier.notify(DeviceChange::Removed(device_id(gone)));
        }
        for new in names.iter().filter(|n| !self.known.contains(n)) {
            self.notifier.notify(DeviceChange::Added(device_id(new)));
        }
        if names.first() != self.known.first() {
            self.notifier.notify(DeviceChange::DefaultChanged);
        }
        self.known = names;
    }
}

struct Control {
    client: Box<dyn JackClient>,
    events: Arc<ControlEvents>,
}

/// The full names of a device's ports, in channel order.
pub(crate) struct DevicePorts {
    /// Ports that send audio: the device's input channels.
    pub(crate) sources: Vec<String>,
    /// Ports that receive audio: the device's output channels.
    pub(crate) sinks: Vec<String>,
}

/// What the device type, its devices and the monitor thread share.
pub(crate) struct Shared {
    server: Arc<dyn JackServer>,
    pub(crate) options: JackOptions,
    /// The client used to list and connect ports; opened on first use, reopened after a loss.
    control: Mutex<Option<Control>>,
    /// Names of this type's own clients, which are not listed as devices.
    own: Mutex<Vec<String>>,
    /// Open devices, each with the name of the client it stands for.
    engines: Mutex<Vec<(Weak<Engine>, String)>>,
    watcher: Mutex<Option<Watcher>>,
    pub(crate) signal: Arc<Signal>,
}

impl Shared {
    fn new(server: Arc<dyn JackServer>, options: JackOptions) -> Arc<Self> {
        Arc::new(Shared {
            server,
            options,
            control: Mutex::new(None),
            own: Mutex::new(Vec::new()),
            engines: Mutex::new(Vec::new()),
            watcher: Mutex::new(None),
            signal: Arc::new(Signal::default()),
        })
    }

    /// Runs `f` with the control client, opening it if needed.
    pub(crate) fn with_control<R>(
        &self,
        f: impl FnOnce(&dyn JackClient) -> R,
    ) -> Result<R, JackError> {
        let mut control = lock(&self.control);
        if control
            .as_ref()
            .is_some_and(|c| !c.events.alive.load(Ordering::Acquire))
        {
            *control = None;
        }
        let c = match &mut *control {
            Some(c) => c,
            empty => {
                let events = Arc::new(ControlEvents {
                    alive: AtomicBool::new(true),
                    signal: Arc::clone(&self.signal),
                });
                let name = format!("{} control", self.options.client_name);
                let mut client = self.server.open_client(&name, events.clone())?;
                // JACK reports a shutdown only to active clients.
                client.activate()?;
                empty.insert(Control { client, events })
            }
        };
        Ok(f(&*c.client))
    }

    /// Opens a client for a device and keeps it out of the device list.
    pub(crate) fn open_client(
        &self,
        events: Arc<dyn ClientEvents>,
    ) -> Result<Box<dyn JackClient>, JackError> {
        // Held across the open, so no listing sees the new client before its name is recorded.
        let mut own = lock(&self.own);
        let client = self.server.open_client(&self.options.client_name, events)?;
        own.push(client.name().to_owned());
        Ok(client)
    }

    /// Closes a client opened by `open_client`.
    pub(crate) fn close_client(&self, client: Box<dyn JackClient>) {
        let mut own = lock(&self.own);
        if let Some(i) = own.iter().position(|n| n == client.name()) {
            own.swap_remove(i);
        }
        drop(client);
    }

    /// The names of the clients that have audio ports, without our own, hardware first.
    fn device_names(&self) -> Result<Vec<String>, JackError> {
        let own = lock(&self.own);
        let ports = self.with_control(|c| c.ports())?;
        let mut names: Vec<String> = Vec::new();
        for physical in [true, false] {
            for p in ports.iter().filter(|p| p.is_physical() == physical) {
                let client = client_of(p.name());
                if !own.iter().any(|o| o == client) && !names.iter().any(|n| n == client) {
                    names.push(client.to_owned());
                }
            }
        }
        Ok(names)
    }

    /// The ports of client `name`, or `None` if it has none.
    pub(crate) fn device_ports(&self, name: &str) -> Result<Option<DevicePorts>, JackError> {
        let ports = self.with_control(|c| c.ports())?;
        let of = |d: PortDirection| -> Vec<String> {
            let mine = |p: &&JackPort| p.direction() == d && client_of(p.name()) == name;
            let max = ChannelMask::MAX_CHANNELS as usize;
            let found = ports.iter().filter(mine).take(max);
            found.map(|p| p.name().to_owned()).collect()
        };
        let found = DevicePorts {
            sources: of(PortDirection::Output),
            sinks: of(PortDirection::Input),
        };
        let any = !found.sources.is_empty() || !found.sinks.is_empty();
        Ok(any.then_some(found))
    }

    /// Lets the monitor stop `engine` when the client `name` or the server goes away.
    pub(crate) fn watch(&self, engine: &Arc<Engine>, name: &str) {
        let mut engines = lock(&self.engines);
        engines.retain(|(e, _)| e.strong_count() > 0);
        engines.push((Arc::downgrade(engine), name.to_owned()));
    }

    /// One pass of the monitor: reports changed devices and stops the callbacks of lost ones.
    fn tick(&self, flags: u8) {
        if flags & Signal::CHANGED != 0 {
            let mut watcher = lock(&self.watcher);
            // Without a server there are no devices.
            let names = self.device_names().unwrap_or_default();
            for (engine, name) in &*lock(&self.engines) {
                if let Some(engine) = engine.upgrade().filter(|_| !names.contains(name)) {
                    engine.set_lost();
                }
            }
            if let Some(w) = &mut *watcher {
                w.update(names);
            }
        }
        let engines = lock(&self.engines).clone();
        for engine in engines.iter().filter_map(|(e, _)| e.upgrade()) {
            if engine.is_lost() {
                engine.retire();
            }
        }
    }

    /// Whether the monitor should look for a server, because nothing can report one starting.
    fn is_waiting_for_server(&self) -> bool {
        lock(&self.watcher).is_some() && lock(&self.control).is_none()
    }
}

/// The owner of the shared state and its monitor thread, held by the device type and its devices.
/// Dropping the last handle ends the thread and closes the control client before it returns.
pub(crate) struct Backend {
    shared: Arc<Shared>,
    monitor: Mutex<Option<JoinHandle<()>>>,
}

impl Deref for Backend {
    type Target = Shared;
    fn deref(&self) -> &Shared {
        &self.shared
    }
}

impl Backend {
    /// Starts the monitor thread if it is not running.
    fn start_monitor(&self) {
        let mut monitor = lock(&self.monitor);
        if monitor.is_some() {
            return;
        }
        let shared = Arc::clone(&self.shared);
        let run = move || {
            loop {
                let flags = shared.signal.flags.swap(0, Ordering::AcqRel);
                if flags & Signal::QUIT != 0 {
                    return;
                }
                if flags != 0 {
                    shared.tick(flags);
                } else if shared.is_waiting_for_server() {
                    std::thread::park_timeout(SERVER_POLL);
                    shared.signal.raise(Signal::CHANGED);
                } else {
                    std::thread::park();
                }
            }
        };
        let spawned = std::thread::Builder::new()
            .name("syrp-jack".to_owned())
            .spawn(run);
        if let Ok(handle) = spawned {
            let _ = self.signal.thread.set(handle.thread().clone());
            // A flag raised before the thread was known would otherwise wait for the next one.
            handle.thread().unpark();
            *monitor = Some(handle);
        }
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.signal.raise(Signal::QUIT);
        if let Some(handle) = lock(&self.monitor).take() {
            let _ = handle.join();
        }
    }
}

/// The client part of a full port name. JACK forbids `:` in client names.
pub(crate) fn client_of(port: &str) -> &str {
    port.split_once(':').map_or(port, |(client, _)| client)
}

/// The JACK backend: every client of the server that has audio ports is a device.
///
/// The sound card is usually the client `system`, and it is the default device. A device's
/// input channels are the ports it sends audio from, and its output channels the ports it
/// receives audio on. Rate and buffer size belong to the server, so each device offers exactly
/// one of each. libjack is loaded at run time; without it the list is empty.
/// ```
/// use syrp_audio_jack::JackDeviceType;
/// use syrp_device_api::AudioDeviceType;
/// let jack = JackDeviceType::new();
/// assert_eq!(jack.name(), "JACK");
/// for device in jack.devices() {
///     println!("{}: {}", device.id(), device.name());
/// }
/// ```
pub struct JackDeviceType {
    shared: Arc<Backend>,
}

impl JackDeviceType {
    /// The backend with default [`JackOptions`]. Does not contact the server yet.
    /// ```
    /// let _jack = syrp_audio_jack::JackDeviceType::new();
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::with_options(JackOptions::new())
    }

    /// The backend with these options.
    /// ```
    /// use syrp_audio_jack::{JackDeviceType, JackOptions};
    /// let _jack = JackDeviceType::with_options(JackOptions::new().with_client_name("Synth"));
    /// ```
    #[must_use]
    pub fn with_options(options: JackOptions) -> Self {
        #[cfg(target_os = "linux")]
        let server = Arc::new(crate::sys::LibJack::new(options.server_name.clone()));
        #[cfg(not(target_os = "linux"))]
        let server = Arc::new(crate::server::NoServer);
        Self::with_server(server, options)
    }

    pub(crate) fn with_server(server: Arc<dyn JackServer>, options: JackOptions) -> Self {
        JackDeviceType {
            shared: Arc::new(Backend {
                shared: Shared::new(server, options),
                monitor: Mutex::new(None),
            }),
        }
    }

    /// Checks that a server can be reached, and says why not.
    ///
    /// # Errors
    /// [`JackError::Unavailable`] without libjack, [`JackError::ServerNotRunning`] without a
    /// server, [`JackError::ClientRefused`] if the server turned the client away,
    /// [`JackError::OtherServerInUse`] while this process has clients on another server.
    /// ```
    /// use syrp_audio_jack::JackDeviceType;
    /// use syrp_device_api::AudioDeviceType;
    /// let jack = JackDeviceType::new();
    /// if jack.probe().is_err() {
    ///     assert!(jack.devices().is_empty());
    /// }
    /// ```
    pub fn probe(&self) -> Result<(), JackError> {
        self.shared.with_control(|_| ())
    }

    /// Every audio port on the server, ours included, in the server's order.
    ///
    /// # Errors
    /// As [`probe`](Self::probe).
    /// ```
    /// use syrp_audio_jack::JackDeviceType;
    /// let jack = JackDeviceType::new();
    /// assert_eq!(jack.ports().is_ok(), jack.probe().is_ok());
    /// ```
    pub fn ports(&self) -> Result<Vec<JackPort>, JackError> {
        self.shared.with_control(|c| c.ports())
    }

    /// Connects two ports of any clients by full name; audio flows from `source` to
    /// `destination`. Connecting connected ports again does nothing. Both clients must be
    /// open: a device's own ports are named after [`JackDevice::client_name`].
    ///
    /// # Errors
    /// As [`probe`](Self::probe), and [`JackError::Connection`] if a port does not exist or
    /// has the wrong direction.
    /// ```
    /// let jack = syrp_audio_jack::JackDeviceType::new();
    /// assert!(jack.connect("nobody:out", "nobody:in").is_err());
    /// ```
    pub fn connect(&self, source: &str, destination: &str) -> Result<(), JackError> {
        self.shared
            .with_control(|c| c.connect(source, destination))?
    }

    /// Removes a connection made by anyone.
    ///
    /// # Errors
    /// As [`probe`](Self::probe), and [`JackError::Connection`] if the ports are not connected.
    /// ```
    /// let jack = syrp_audio_jack::JackDeviceType::new();
    /// assert!(jack.disconnect("nobody:out", "nobody:in").is_err());
    /// ```
    pub fn disconnect(&self, source: &str, destination: &str) -> Result<(), JackError> {
        self.shared
            .with_control(|c| c.disconnect(source, destination))?
    }

    /// Creates a closed device, like [`AudioDeviceType::create`], but keeps the concrete type
    /// and the full error.
    ///
    /// # Errors
    /// As [`probe`](Self::probe), and [`DeviceError::NotFound`] (wrapped) for an unknown `id`.
    /// ```
    /// use syrp_audio_jack::JackDeviceType;
    /// use syrp_device_api::DeviceId;
    /// assert!(JackDeviceType::new().create_jack(&DeviceId::new("jack:no such client")).is_err());
    /// ```
    pub fn create_jack(&self, id: &DeviceId) -> Result<JackDevice, JackError> {
        let name = id.as_str().strip_prefix(ID_PREFIX);
        let known = self.shared.device_names()?;
        let name = name
            .filter(|n| known.iter().any(|k| k == n))
            .ok_or(DeviceError::NotFound)?;
        let ports = self
            .shared
            .device_ports(name)?
            .ok_or(DeviceError::NotFound)?;
        self.shared.start_monitor();
        let info = DeviceInfo::new(id.clone(), name);
        Ok(JackDevice::new(Arc::clone(&self.shared), info, ports))
    }
}

impl Default for JackDeviceType {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for JackDeviceType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JackDeviceType")
            .field("options", &self.shared.options)
            .finish_non_exhaustive()
    }
}

impl AudioDeviceType for JackDeviceType {
    fn name(&self) -> &str {
        "JACK"
    }

    fn devices(&self) -> Vec<DeviceInfo> {
        let names = self.shared.device_names().unwrap_or_default();
        let info = |n: String| DeviceInfo::new(device_id(&n), n);
        names.into_iter().map(info).collect()
    }

    fn default_device(&self) -> Option<DeviceId> {
        // Hardware clients are listed first.
        self.devices().first().map(|d| d.id().clone())
    }

    fn create(&self, id: &DeviceId) -> Result<Box<dyn AudioDevice>, DeviceError> {
        Ok(Box::new(self.create_jack(id)?))
    }

    fn set_change_notifier(&self, notifier: Option<DeviceChangeNotifier>) {
        let on = notifier.is_some();
        {
            // Held while listing, so a change after the listing reaches the new watcher.
            let mut watcher = lock(&self.shared.watcher);
            *watcher = notifier.map(|notifier| Watcher {
                notifier,
                known: self.shared.device_names().unwrap_or_default(),
            });
        }
        if on {
            self.shared.start_monitor();
        }
    }
}
