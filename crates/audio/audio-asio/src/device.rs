// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`AsioDevice`]: one driver, from probing to streaming.

use std::fmt;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, Weak};

use syrp_device_api::{
    AudioCallback, AudioDevice, AudioDeviceSetup, DeviceChange, DeviceChangeNotifier, DeviceError,
    DeviceInfo,
};
use syrp_loop_api::{Task, TaskSender};

use crate::caps::Caps;
use crate::driver::{AsioDriver, Catalog, Channel, Direction};
use crate::error::{AsioError, AsioErrorKind};
use crate::host::{Claim, Counts, Engine, HOST, Plan, Watcher, lock};

/// The notifier slot a device type shares with its devices.
pub(crate) type SharedNotifier = Arc<Mutex<Option<DeviceChangeNotifier>>>;

/// One ASIO driver.
///
/// ASIO callbacks do not say which device they are for, so a process can have one ASIO device
/// open at a time: opening another fails with [`AsioErrorKind::DeviceInUse`].
///
/// When the driver asks for a reset or reports a new buffer size, latency or sample rate, the
/// device stops and closes itself on the message thread, and the device type's
/// [`DeviceChangeNotifier`] gets [`DeviceChange::Removed`] and then [`DeviceChange::Added`] for
/// this device. [`open`](AudioDevice::open) then reads the driver's new values.
///
/// The [`AudioDevice`] methods return the nearest [`DeviceError`]; the `try_` methods here do
/// the same work and return the [`AsioError`].
/// ```no_run
/// use syrp_audio_asio::AsioDeviceType;
/// use syrp_device_api::{AudioDevice, AudioDeviceSetup, AudioDeviceType, ChannelMask};
/// use syrp_loop_api::{ManualLoop, MessageLoop};
/// let ty = AsioDeviceType::new(ManualLoop::new().task_sender());
/// let mut dev = ty.create_device(ty.devices()[0].id())?;
/// let setup = AudioDeviceSetup::new(48_000.0, dev.preferred_buffer_size())
///     .with_outputs(ChannelMask::first(2));
/// dev.try_open(&setup)?;
/// # Ok::<(), syrp_audio_asio::AsioError>(())
/// ```
#[doc(alias = "AudioIODevice")]
pub struct AsioDevice {
    info: DeviceInfo,
    core: Arc<Mutex<Core>>,
    sender: TaskSender,
    notifier: SharedNotifier,
}

struct Core {
    info: DeviceInfo,
    catalog: Arc<dyn Catalog>,
    caps: Arc<Caps>,
    latencies: (u32, u32),
    counts: Arc<Counts>,
    /// Loaded while the device is open, or since its control panel was shown.
    loaded: Option<Loaded>,
    session: Option<Session>,
    /// Counts attempts to open, so that a late change message cannot close a newer one.
    sessions: u64,
    running: bool,
    /// The driver asked for a reset; `open` clears it.
    lost: bool,
    /// The callback a reset stopped, kept for `stop` to return.
    parked: Option<Box<dyn AudioCallback>>,
}

struct Loaded {
    driver: Box<dyn AsioDriver>,
    claim: Claim,
}

struct Session {
    setup: AudioDeviceSetup,
    engine: Arc<Engine>,
    _watcher: Watcher,
}

impl AsioDevice {
    /// Reads what the driver offers. The driver is unloaded again before this returns.
    pub(crate) fn probe(
        info: DeviceInfo,
        catalog: Arc<dyn Catalog>,
        sender: TaskSender,
        notifier: SharedNotifier,
    ) -> Result<Self, AsioError> {
        let caps = match HOST.open_caps(info.id()) {
            Some(caps) => caps?,
            None => {
                let mut driver = catalog.load(info.id())?;
                driver.init()?;
                Arc::new(Caps::probe(driver.as_mut())?)
            }
        };
        let core = Core {
            info: info.clone(),
            catalog,
            latencies: caps.latencies,
            caps,
            counts: Arc::default(),
            loaded: None,
            session: None,
            sessions: 0,
            running: false,
            lost: false,
            parked: None,
        };
        Ok(AsioDevice {
            info,
            core: Arc::new(Mutex::new(core)),
            sender,
            notifier,
        })
    }

    /// The buffer size the driver prefers, in frames: the one to open with unless the user
    /// chose another.
    /// ```no_run
    /// # fn f(dev: &syrp_audio_asio::AsioDevice) {
    /// use syrp_device_api::AudioDevice;
    /// assert!(dev.available_buffer_sizes().contains(&dev.preferred_buffer_size()));
    /// # }
    /// ```
    #[doc(alias = "getDefaultBufferSize")]
    #[must_use]
    pub fn preferred_buffer_size(&self) -> u32 {
        lock(&self.core).caps.preferred_size
    }

    /// How often the driver has said it lost sync since the device was opened. The backend
    /// takes no other action.
    /// ```no_run
    /// # fn f(dev: &syrp_audio_asio::AsioDevice) {
    /// println!("{} resyncs", dev.resync_count());
    /// # }
    /// ```
    #[must_use]
    pub fn resync_count(&self) -> u64 {
        lock(&self.core).counts.resyncs.load(Ordering::Relaxed)
    }

    /// Opens the driver's own settings window. Some drivers return at once and others when the
    /// user closes the window. If the device is closed this loads the driver, which then counts
    /// as the process's one open ASIO device until [`close`](AudioDevice::close) or drop.
    ///
    /// # Errors
    /// [`AsioErrorKind::DeviceInUse`] if another ASIO device is open, or the driver's error.
    /// ```no_run
    /// # fn f(dev: &mut syrp_audio_asio::AsioDevice) -> Result<(), syrp_audio_asio::AsioError> {
    /// dev.show_control_panel()?;
    /// # Ok(()) }
    /// ```
    #[doc(alias = "showControlPanel")]
    pub fn show_control_panel(&mut self) -> Result<(), AsioError> {
        lock(&self.core).ensure_loaded()?.driver.control_panel()
    }

    /// [`AudioDevice::open`] with the ASIO error.
    ///
    /// # Errors
    /// [`AsioErrorKind::DeviceInUse`] if another ASIO device is open;
    /// [`DeviceError::UnsupportedSetup`] for a rate, size or channel the driver lacks, or no
    /// channel at all; otherwise what loading or preparing the driver failed with. The device
    /// is then closed.
    /// ```no_run
    /// # use syrp_device_api::{AudioDeviceSetup, ChannelMask};
    /// # fn f(dev: &mut syrp_audio_asio::AsioDevice) -> Result<(), syrp_audio_asio::AsioError> {
    /// dev.try_open(&AudioDeviceSetup::new(48e3, 256).with_outputs(ChannelMask::first(2)))?;
    /// # Ok(()) }
    /// ```
    pub fn try_open(&mut self, setup: &AudioDeviceSetup) -> Result<(), AsioError> {
        self.close();
        let watcher = self.spawn_watcher()?;
        let mut core = lock(&self.core);
        let opened = core.open(setup, watcher);
        if opened.is_err() {
            core.release();
        }
        opened
    }

    /// [`AudioDevice::start`] with the ASIO error.
    ///
    /// # Errors
    /// [`DeviceError::NotOpen`], [`DeviceError::AlreadyRunning`],
    /// [`DeviceError::Disconnected`] after a driver reset, or the driver's error. The callback
    /// is dropped.
    /// ```no_run
    /// # use syrp_device_api::AudioCallback;
    /// # fn f(dev: &mut syrp_audio_asio::AsioDevice, callback: Box<dyn AudioCallback>) -> Result<(), syrp_audio_asio::AsioError> {
    /// dev.try_start(callback)?;
    /// # Ok(()) }
    /// ```
    pub fn try_start(&mut self, mut callback: Box<dyn AudioCallback>) -> Result<(), AsioError> {
        let (setup, session) = lock(&self.core).startable()?;
        // Outside the lock, so the callback may take its time while a reset arrives.
        callback.about_to_start(&setup);
        let mut core = lock(&self.core);
        let started = match core.startable() {
            Ok((_, now)) if now == session => core.start(callback),
            Ok(_) => {
                let e = AsioError::contract(DeviceError::Disconnected, "start");
                Err((e, Some(callback)))
            }
            Err(e) => Err((e, Some(callback))),
        };
        drop(core);
        started.map_err(|(e, callback)| {
            if let Some(mut callback) = callback {
                callback.stopped();
            }
            e
        })
    }

    /// A watcher that posts the change to the message thread, for the session about to open.
    fn spawn_watcher(&self) -> Result<Watcher, AsioError> {
        let session = {
            let mut core = lock(&self.core);
            core.sessions += 1;
            core.sessions
        };
        let core = Arc::downgrade(&self.core);
        let notifier = Arc::clone(&self.notifier);
        let sender = self.sender.clone();
        Watcher::spawn(move || {
            let (core, notifier) = (Weak::clone(&core), Arc::clone(&notifier));
            sender.post(Task::new(move |_mt| {
                driver_changed(&core, session, &notifier);
            }));
        })
    }
}

/// Runs on the message thread when the driver has said that it changed: stops and closes the
/// device, then tells the notifier.
fn driver_changed(core: &Weak<Mutex<Core>>, session: u64, notifier: &SharedNotifier) {
    let Some(core) = core.upgrade() else { return };
    let mut open = lock(&core);
    if open.session.is_none() || open.sessions != session {
        return;
    }
    let callback = open.halt();
    open.release();
    open.lost = true;
    let id = open.info.id().clone();
    drop(open);
    if let Some(mut callback) = callback {
        callback.stopped();
        let mut core = lock(&core);
        if core.lost && core.sessions == session {
            core.parked = Some(callback);
        }
    }
    let notifier = lock(notifier).clone();
    if let Some(notifier) = notifier {
        notifier.notify(DeviceChange::Removed(id.clone()));
        notifier.notify(DeviceChange::Added(id));
    }
}

impl Core {
    /// Loads and initialises the driver if it is not loaded, and reads what it offers now.
    fn ensure_loaded(&mut self) -> Result<&mut Loaded, AsioError> {
        let loaded = match self.loaded.take() {
            Some(loaded) => loaded,
            None => {
                let claim = HOST.claim(self.info.id())?;
                let mut driver = self.catalog.load(self.info.id())?;
                driver.init()?;
                self.caps = Arc::new(Caps::probe(driver.as_mut())?);
                self.latencies = self.caps.latencies;
                claim.publish_caps(Arc::clone(&self.caps));
                Loaded { driver, claim }
            }
        };
        Ok(self.loaded.insert(loaded))
    }

    /// On an error the caller must `release`.
    fn open(&mut self, setup: &AudioDeviceSetup, watcher: Watcher) -> Result<(), AsioError> {
        self.ensure_loaded()?;
        self.caps.check(setup)?;
        let channels: Vec<(Direction, u32)> = (setup.inputs().iter())
            .map(|channel| (Direction::Input, channel))
            .chain((setup.outputs().iter()).map(|channel| (Direction::Output, channel)))
            .collect();
        let sample_types = channels
            .iter()
            .map(|(direction, index)| {
                let list: &[Channel] = match direction {
                    Direction::Input => &self.caps.inputs,
                    Direction::Output => &self.caps.outputs,
                };
                list[*index as usize].sample_type
            })
            .collect::<Option<Vec<_>>>()
            .ok_or(AsioError::new(AsioErrorKind::UnsupportedSampleType, "open"))?;

        let counts = Arc::<Counts>::default();
        let engine = Engine::new(setup.sample_rate(), Arc::clone(&counts), watcher.signal());
        let engine = Arc::new(engine);
        self.counts = counts;
        let Loaded { driver, claim } = self.ensure_loaded()?;
        // Some drivers ask for a reset whenever a rate is set, even the one they run at. One
        // that cannot tell its rate gets it set.
        if driver.sample_rate().ok() != Some(setup.sample_rate()) {
            driver.set_sample_rate(setup.sample_rate())?;
        }
        // Before the buffers exist, because creating them may already send messages.
        claim.install(Arc::clone(&engine));
        let halves = driver.create_buffers(&channels, setup.buffer_size())?;
        if halves.len() != channels.len() {
            let kind = AsioErrorKind::InvalidReport;
            return Err(AsioError::new(kind, "create buffers"));
        }
        let output_ready = driver.output_ready();
        // The latency can depend on the buffer size, so ask again.
        let latencies = driver.latencies()?;
        engine.set_plan(Plan::new(
            setup.buffer_size(),
            setup.inputs().count(),
            halves,
            sample_types,
            output_ready,
        ));
        self.latencies = latencies;
        self.session = Some(Session {
            setup: *setup,
            engine,
            _watcher: watcher,
        });
        Ok(())
    }

    /// The setup and number of the open session, if a callback can start on it.
    fn startable(&self) -> Result<(AudioDeviceSetup, u64), AsioError> {
        let error = match &self.session {
            Some(_) if self.running => DeviceError::AlreadyRunning,
            Some(session) => return Ok((session.setup, self.sessions)),
            None if self.lost => DeviceError::Disconnected,
            None => DeviceError::NotOpen,
        };
        Err(AsioError::contract(error, "start"))
    }

    /// Starts the driver. An error comes with the callback, whose `stopped` the caller must
    /// call.
    fn start(
        &mut self,
        callback: Box<dyn AudioCallback>,
    ) -> Result<(), (AsioError, Option<Box<dyn AudioCallback>>)> {
        let (Some(loaded), Some(session)) = (&mut self.loaded, &self.session) else {
            let e = AsioError::contract(DeviceError::NotOpen, "start");
            return Err((e, Some(callback)));
        };
        // First, because drivers switch buffers while they start.
        session.engine.attach(callback);
        if let Err(e) = loaded.driver.start() {
            return Err((e, session.engine.detach()));
        }
        self.running = true;
        Ok(())
    }

    /// Stops the driver and takes the callback, whose `stopped` the caller must call.
    fn halt(&mut self) -> Option<Box<dyn AudioCallback>> {
        if !std::mem::take(&mut self.running) {
            return None;
        }
        if let Some(loaded) = &mut self.loaded {
            // A driver that fails to stop is about to be unloaded or restarted anyway, and
            // without a callback its buffer switches only write silence.
            let _failed = loaded.driver.stop();
        }
        self.session.as_ref()?.engine.detach()
    }

    /// Frees the buffers, unloads the driver and lets another device open. The driver must
    /// have been halted.
    fn release(&mut self) {
        if let Some(Loaded { mut driver, claim }) = self.loaded.take() {
            // Before the buffers go, so that a late switch cannot reach them.
            claim.uninstall();
            driver.dispose_buffers();
            // The session holds the driver's output-ready signal, so it goes first; the claim
            // goes last, once the driver is unloaded.
            self.session = None;
            drop(driver);
            drop(claim);
        }
        self.session = None;
    }
}

impl AudioDevice for AsioDevice {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn input_channel_names(&self) -> Vec<String> {
        let core = lock(&self.core);
        core.caps.inputs.iter().map(|c| c.name.clone()).collect()
    }

    fn output_channel_names(&self) -> Vec<String> {
        let core = lock(&self.core);
        core.caps.outputs.iter().map(|c| c.name.clone()).collect()
    }

    fn available_sample_rates(&self) -> Vec<f64> {
        lock(&self.core).caps.rates.clone()
    }

    fn available_buffer_sizes(&self) -> Vec<u32> {
        lock(&self.core).caps.sizes.clone()
    }

    fn open(&mut self, setup: &AudioDeviceSetup) -> Result<(), DeviceError> {
        Ok(self.try_open(setup)?)
    }

    fn close(&mut self) {
        drop(self.stop());
        let mut core = lock(&self.core);
        core.release();
        core.lost = false;
        let parked = core.parked.take();
        drop(core);
        drop(parked);
    }

    fn current_setup(&self) -> Option<AudioDeviceSetup> {
        lock(&self.core).session.as_ref().map(|s| s.setup)
    }

    fn start(&mut self, callback: Box<dyn AudioCallback>) -> Result<(), DeviceError> {
        Ok(self.try_start(callback)?)
    }

    fn stop(&mut self) -> Option<Box<dyn AudioCallback>> {
        let mut core = lock(&self.core);
        if let Some(mut callback) = core.halt() {
            drop(core);
            callback.stopped();
            return Some(callback);
        }
        core.parked.take()
    }

    fn is_running(&self) -> bool {
        lock(&self.core).running
    }

    fn input_latency(&self) -> u32 {
        lock(&self.core).latencies.0
    }

    fn output_latency(&self) -> u32 {
        lock(&self.core).latencies.1
    }

    fn xrun_count(&self) -> Option<u64> {
        Some(lock(&self.core).counts.overloads.load(Ordering::Relaxed))
    }
}

impl Drop for AsioDevice {
    fn drop(&mut self) {
        self.close();
    }
}

impl fmt::Debug for AsioDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AsioDevice")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}
