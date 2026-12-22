//! `PipeWireDeviceType`: the sinks and sources of one PipeWire daemon.

use std::fmt;
use std::ops::Deref;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use syrp_device_api::{
    AudioDevice, AudioDeviceType, DeviceChange, DeviceChangeNotifier, DeviceError, DeviceId,
    DeviceInfo,
};
use syrp_thread::{Thread, ThreadHandle};

use crate::engine::Engine;
use crate::graph::{Feed, Graph};
use crate::seam::{PwConnection, PwCore, Signal, lock};
use crate::{PipeWireDevice, PipeWireError};

/// How often the monitor looks for a daemon while a notifier is installed and none runs.
const DAEMON_POLL: Duration = Duration::from_secs(2);

/// How a [`PipeWireDeviceType`] reaches its daemon and names its nodes.
/// ```
/// use syrp_audio_pipewire::PipeWireOptions;
/// let o = PipeWireOptions::new().with_node_name("My Synth");
/// assert_eq!((o.node_name(), o.remote_name()), ("My Synth", None));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipeWireOptions {
    node_name: String,
    remote_name: Option<String>,
}

impl PipeWireOptions {
    /// Node name `Syrp` on the user's default daemon.
    /// ```
    /// assert_eq!(syrp_audio_pipewire::PipeWireOptions::new().node_name(), "Syrp");
    /// ```
    #[must_use]
    pub fn new() -> Self {
        PipeWireOptions {
            node_name: "Syrp".to_owned(),
            remote_name: None,
        }
    }

    /// The name other PipeWire applications see.
    /// ```
    /// let o = syrp_audio_pipewire::PipeWireOptions::new().with_node_name("Synth");
    /// assert_eq!(o.node_name(), "Synth");
    /// ```
    #[must_use]
    pub fn with_node_name(mut self, name: impl Into<String>) -> Self {
        self.node_name = name.into();
        self
    }

    /// Uses the daemon with this name, or whose socket has this absolute path, instead of the
    /// default one.
    /// ```
    /// let o = syrp_audio_pipewire::PipeWireOptions::new().with_remote_name("pipewire-1");
    /// assert_eq!(o.remote_name(), Some("pipewire-1"));
    /// ```
    #[must_use]
    pub fn with_remote_name(mut self, name: impl Into<String>) -> Self {
        self.remote_name = Some(name.into());
        self
    }

    /// The node name.
    /// ```
    /// assert_eq!(syrp_audio_pipewire::PipeWireOptions::new().node_name(), "Syrp");
    /// ```
    #[must_use]
    pub fn node_name(&self) -> &str {
        &self.node_name
    }

    /// The daemon's name or socket path, or `None` for the default daemon.
    /// ```
    /// assert_eq!(syrp_audio_pipewire::PipeWireOptions::new().remote_name(), None);
    /// ```
    #[must_use]
    pub fn remote_name(&self) -> Option<&str> {
        self.remote_name.as_deref()
    }
}

impl Default for PipeWireOptions {
    fn default() -> Self {
        Self::new()
    }
}

/// The installed notifier and what it was last told.
struct Watcher {
    notifier: DeviceChangeNotifier,
    known: Listing,
}

/// The device names and the default at one moment.
#[derive(Default, PartialEq)]
struct Listing {
    names: Vec<String>,
    default: Option<String>,
}

impl Listing {
    fn of(graph: &Graph) -> Self {
        Listing {
            names: graph.devices().map(|n| n.name.clone()).collect(),
            default: graph.default_device().map(str::to_owned),
        }
    }
}

impl Watcher {
    /// Tells the notifier how `now` differs from the last listing.
    fn update(&mut self, now: Listing) {
        let id = |n: &String| DeviceId::new(n.clone());
        for gone in self.known.names.iter().filter(|n| !now.names.contains(n)) {
            self.notifier.notify(DeviceChange::Removed(id(gone)));
        }
        for new in now.names.iter().filter(|n| !self.known.names.contains(n)) {
            self.notifier.notify(DeviceChange::Added(id(new)));
        }
        if now.default != self.known.default {
            self.notifier.notify(DeviceChange::DefaultChanged);
        }
        self.known = now;
    }
}

/// A connection and the graph it feeds.
#[derive(Clone)]
pub(crate) struct Connected {
    pub(crate) connection: Arc<dyn PwConnection>,
    pub(crate) feed: Arc<Feed>,
}

/// An open device's engine and the names of the nodes it needs.
type Watched = (Weak<Engine>, Vec<String>);

/// What the device type, its devices and the monitor thread share.
pub(crate) struct Shared {
    core: Arc<dyn PwCore>,
    pub(crate) options: PipeWireOptions,
    /// Opened on first use, and again after the daemon went away.
    connected: Mutex<Option<Connected>>,
    engines: Mutex<Vec<Watched>>,
    watcher: Mutex<Option<Watcher>>,
    pub(crate) signal: Arc<Signal>,
}

impl Shared {
    /// The live connection, opened if needed.
    pub(crate) fn connect(&self) -> Result<Connected, PipeWireError> {
        let mut connected = lock(&self.connected);
        if let Some(c) = &*connected {
            if !c.feed.read(|g| g.dead) {
                return Ok(c.clone());
            }
            // Devices opened over the old connection are gone, whatever the new one lists.
            for (engine, _) in &*lock(&self.engines) {
                if let Some(engine) = engine.upgrade() {
                    engine.set_lost();
                }
            }
            self.signal.raise(Signal::LOST);
            *connected = None;
        }
        let feed = Arc::new(Feed::new(Arc::clone(&self.signal)));
        let connection = self.core.connect(Arc::clone(&feed))?;
        let new = Connected { connection, feed };
        *connected = Some(new.clone());
        Ok(new)
    }

    pub(crate) fn read<R>(&self, f: impl FnOnce(&Graph) -> R) -> Result<R, PipeWireError> {
        Ok(self.connect()?.feed.read(f))
    }

    /// Lets the monitor stop `engine` when one of `nodes` or the daemon goes away.
    pub(crate) fn watch(&self, engine: &Arc<Engine>, nodes: Vec<String>) {
        let mut engines = lock(&self.engines);
        engines.retain(|(e, _)| e.strong_count() > 0);
        engines.push((Arc::downgrade(engine), nodes));
    }

    /// One pass of the monitor: reports changed devices and stops the callbacks of lost ones.
    fn tick(&self, flags: u8) {
        if flags & Signal::CHANGED != 0 {
            let mut watcher = lock(&self.watcher);
            // Without a daemon there are no devices.
            let now = self.read(Listing::of).unwrap_or_default();
            for (engine, nodes) in &*lock(&self.engines) {
                let gone = nodes.iter().any(|n| !now.names.contains(n));
                if let Some(engine) = engine.upgrade().filter(|_| gone) {
                    engine.set_lost();
                }
            }
            if let Some(w) = &mut *watcher {
                w.update(now);
            }
        }
        let engines = lock(&self.engines).clone();
        for engine in engines.iter().filter_map(|(e, _)| e.upgrade()) {
            if engine.is_lost() {
                engine.retire();
            }
        }
    }

    /// Whether the monitor should look for a daemon, because nothing can report one starting.
    fn is_waiting_for_daemon(&self) -> bool {
        lock(&self.watcher).is_some() && lock(&self.connected).is_none()
    }
}

/// The owner of the shared state and its monitor thread, held by the device type and its devices.
/// Dropping the last handle ends the thread and the connection before it returns.
pub(crate) struct Backend {
    shared: Arc<Shared>,
    monitor: Mutex<Option<ThreadHandle>>,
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
        let spawned = Thread::builder("syrp-pw-monitor").spawn(move |_| {
            shared.signal.attach();
            loop {
                let flags = shared.signal.take();
                if flags & Signal::QUIT != 0 {
                    return;
                }
                if flags != 0 {
                    shared.tick(flags);
                } else if shared.is_waiting_for_daemon() {
                    std::thread::park_timeout(DAEMON_POLL);
                    shared.signal.raise(Signal::CHANGED);
                } else {
                    std::thread::park();
                }
            }
        });
        *monitor = spawned.ok();
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.signal.raise(Signal::QUIT);
        // Dropping the handle waits for the thread.
        lock(&self.monitor).take();
    }
}

/// The PipeWire backend: audio sinks, sources and duplex nodes are devices.
///
/// A [`DeviceId`] is the node's `node.name`, which is the same after a restart; the display
/// name is its description. A sink has only outputs and a source only inputs, because PipeWire
/// lists the two halves of a sound card separately; use
/// [`create_duplex`](Self::create_duplex) for both at once. The default device follows the
/// default sink the session manager sets. libpipewire is loaded at run time; without it, or
/// without a daemon, the list is empty.
/// ```
/// use syrp_audio_pipewire::PipeWireDeviceType;
/// use syrp_device_api::AudioDeviceType;
/// let pipewire = PipeWireDeviceType::new();
/// assert_eq!(pipewire.name(), "PipeWire");
/// for device in pipewire.devices() {
///     println!("{}: {}", device.id(), device.name());
/// }
/// ```
pub struct PipeWireDeviceType {
    backend: Arc<Backend>,
}

impl PipeWireDeviceType {
    /// The backend with default [`PipeWireOptions`]. Does not contact the daemon yet.
    /// ```
    /// let _pipewire = syrp_audio_pipewire::PipeWireDeviceType::new();
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::with_options(PipeWireOptions::new())
    }

    /// The backend with these options.
    /// ```
    /// use syrp_audio_pipewire::{PipeWireDeviceType, PipeWireOptions};
    /// let _pw = PipeWireDeviceType::with_options(PipeWireOptions::new().with_node_name("Synth"));
    /// ```
    #[must_use]
    pub fn with_options(options: PipeWireOptions) -> Self {
        #[cfg(target_os = "linux")]
        let core = Arc::new(crate::sys::LibPipeWire::new(options.remote_name.clone()));
        #[cfg(not(target_os = "linux"))]
        let core = Arc::new(crate::seam::NoCore);
        Self::with_core(core, options)
    }

    pub(crate) fn with_core(core: Arc<dyn PwCore>, options: PipeWireOptions) -> Self {
        PipeWireDeviceType {
            backend: Arc::new(Backend {
                shared: Arc::new(Shared {
                    core,
                    options,
                    connected: Mutex::new(None),
                    engines: Mutex::new(Vec::new()),
                    watcher: Mutex::new(None),
                    signal: Arc::new(Signal::default()),
                }),
                monitor: Mutex::new(None),
            }),
        }
    }

    /// Checks that a daemon can be reached, and says why not.
    ///
    /// # Errors
    /// [`PipeWireError::Unavailable`] without libpipewire, [`PipeWireError::DaemonNotRunning`]
    /// without a daemon, [`PipeWireError::Timeout`] if it does not answer.
    /// ```
    /// use syrp_audio_pipewire::PipeWireDeviceType;
    /// use syrp_device_api::AudioDeviceType;
    /// let pipewire = PipeWireDeviceType::new();
    /// if pipewire.probe().is_err() {
    ///     assert!(pipewire.devices().is_empty());
    /// }
    /// ```
    pub fn probe(&self) -> Result<(), PipeWireError> {
        self.backend.read(|_| ())
    }

    /// Creates a closed device, like [`AudioDeviceType::create`], but keeps the concrete type
    /// and the full error.
    ///
    /// # Errors
    /// As [`probe`](Self::probe), and [`DeviceError::NotFound`] (wrapped) for an unknown `id`.
    /// ```
    /// use syrp_audio_pipewire::PipeWireDeviceType;
    /// use syrp_device_api::DeviceId;
    /// let r = PipeWireDeviceType::new().create_pipewire(&DeviceId::new("no such node"));
    /// assert!(r.is_err());
    /// ```
    pub fn create_pipewire(&self, id: &DeviceId) -> Result<PipeWireDevice, PipeWireError> {
        self.create_pair(id, None)
    }

    /// Creates a closed device that plays to `output` and records from `input` in the same
    /// callback, through one PipeWire node. Its [`info`](AudioDevice::info) is `output`'s.
    /// With a sink as `input` it records what that sink plays.
    ///
    /// # Errors
    /// As [`create_pipewire`](Self::create_pipewire), for either id.
    /// ```no_run
    /// use syrp_audio_pipewire::PipeWireDeviceType;
    /// use syrp_device_api::DeviceId;
    /// let (speakers, microphone) = (DeviceId::new("alsa_output.usb"), DeviceId::new("alsa_input.usb"));
    /// let _headset = PipeWireDeviceType::new().create_duplex(&speakers, &microphone)?;
    /// # Ok::<(), syrp_audio_pipewire::PipeWireError>(())
    /// ```
    pub fn create_duplex(
        &self,
        output: &DeviceId,
        input: &DeviceId,
    ) -> Result<PipeWireDevice, PipeWireError> {
        self.create_pair(output, Some(input.as_str().to_owned()))
    }

    fn create_pair(
        &self,
        id: &DeviceId,
        input: Option<String>,
    ) -> Result<PipeWireDevice, PipeWireError> {
        let label = self.backend.read(|g| {
            let known = input.as_deref().is_none_or(|n| g.node(n).is_some());
            let node = g.node(id.as_str()).filter(|_| known);
            node.map(|n| n.label.clone())
        })?;
        let info = DeviceInfo::new(id.clone(), label.ok_or(DeviceError::NotFound)?);
        self.backend.start_monitor();
        Ok(PipeWireDevice::new(Arc::clone(&self.backend), info, input))
    }
}

impl Default for PipeWireDeviceType {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for PipeWireDeviceType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PipeWireDeviceType")
            .field("options", &self.backend.options)
            .finish_non_exhaustive()
    }
}

impl AudioDeviceType for PipeWireDeviceType {
    fn name(&self) -> &str {
        "PipeWire"
    }

    fn devices(&self) -> Vec<DeviceInfo> {
        let list = self.backend.read(|g| {
            let info = |n: &crate::graph::Node| {
                DeviceInfo::new(DeviceId::new(n.name.clone()), n.label.clone())
            };
            g.devices().map(info).collect()
        });
        list.unwrap_or_default()
    }

    fn default_device(&self) -> Option<DeviceId> {
        let name = self.backend.read(|g| g.default_device().map(DeviceId::new));
        name.ok().flatten()
    }

    fn create(&self, id: &DeviceId) -> Result<Box<dyn AudioDevice>, DeviceError> {
        Ok(Box::new(self.create_pipewire(id)?))
    }

    fn set_change_notifier(&self, notifier: Option<DeviceChangeNotifier>) {
        let on = notifier.is_some();
        {
            // Held while listing, so a change after the listing reaches the new watcher.
            let mut watcher = lock(&self.backend.watcher);
            *watcher = notifier.map(|notifier| Watcher {
                notifier,
                known: self.backend.read(Listing::of).unwrap_or_default(),
            });
        }
        if on {
            self.backend.start_monitor();
        }
    }
}
