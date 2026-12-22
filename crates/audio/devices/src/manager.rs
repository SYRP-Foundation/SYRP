// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`AudioDeviceManager`].

use std::cell::{Ref, RefCell};
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_device_api::{AudioDevice, AudioDeviceType, DeviceId, DeviceRtCtx};
use syrp_events::{ChangeBroadcaster, Subscription};
use syrp_loop_api::{MessageThread, TaskSender};

use crate::{DeviceSetup, DevicesError};

/// Opens an audio device and follows it through changes of settings.
///
/// An app has one manager for its lifetime. It registers the platform's backends with
/// [`add_device_type`](Self::add_device_type) and opens a device with
/// [`set_audio_device_setup`](Self::set_audio_device_setup).
///
/// The manager lives on the message thread. Dropping it closes the device.
///
/// ```
/// use syrp_device_api::fake::{FakeAudioDeviceType, FakeAudioSpec};
/// use syrp_devices::{AudioDeviceManager, DeviceSetup};
/// use syrp_loop_api::{ManualLoop, MessageLoop};
/// let backend = FakeAudioDeviceType::new();
/// backend.add_device(FakeAudioSpec::new("Interface", 2, 2));
///
/// let lp = ManualLoop::new();
/// lp.with_token(|mt| {
///     let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
///     manager.add_device_type(mt, Box::new(backend))?;
///     let id = manager.device_types(mt)[0].default_device();
///     manager.set_audio_device_setup(mt, &DeviceSetup::default().with_device(id), true)?;
///     assert_eq!(manager.current_device(mt).unwrap().info().name(), "Interface");
///     Ok::<(), syrp_devices::DevicesError>(())
/// })?;
/// # Ok::<(), syrp_devices::DevicesError>(())
/// ```
pub struct AudioDeviceManager {
    shared: Rc<Shared>,
    /// Tells listeners that a setting or the list of devices changed.
    changes: Arc<ChangeBroadcaster>,
}

/// Behind an `Rc` so that a hot-plug listener can reach it too (the next increment).
struct Shared {
    state: RefCell<State>,
}

impl Shared {
    fn edit<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        f(&mut self.state.borrow_mut())
    }
}

/// A device setup together with the type it belongs to.
#[derive(Clone)]
struct Choice {
    ty: usize,
    setup: DeviceSetup,
}

struct State {
    types: Vec<Box<dyn AudioDeviceType>>,
    /// Index into `types`.
    current_type: Option<usize>,
    /// Open and running, or `None`.
    device: Option<Box<dyn AudioDevice>>,
    /// How many input and output channels the app asked for.
    needed: (u32, u32),
    /// What was opened last, for restarting.
    last: Option<Choice>,
    changes: Arc<ChangeBroadcaster>,
}

impl State {
    fn is_open(&self, ty: usize, id: &DeviceId) -> bool {
        let open = self.device.as_ref();
        self.current_type == Some(ty) && open.is_some_and(|d| d.info().id() == id)
    }

    /// Opens and starts the device that `setup` names, in place of the current one. Nothing
    /// happens to the current one if the setup cannot work.
    fn open(&mut self, ty: usize, setup: &DeviceSetup) -> Result<(), DevicesError> {
        let Some(id) = setup.device() else {
            self.close();
            return Ok(());
        };
        // The same device keeps its handle: some drivers can only be loaded once.
        let created = match self.is_open(ty, id) {
            true => None,
            false => Some(self.types[ty].create(id)?),
        };
        let Some(device) = created.as_deref().or(self.device.as_deref()) else {
            return Err(DevicesError::NoDevice);
        };
        let resolved = setup.resolve(device, self.needed)?;
        if created.is_none() && device.is_running() && device.current_setup() == Some(resolved) {
            return Ok(());
        }
        let old = self.device.take();
        let mut device = match (created, old) {
            (Some(created), old) => {
                drop(old.map(stopped_and_closed));
                created
            }
            (None, Some(old)) => stopped_and_closed(old),
            (None, None) => return Err(DevicesError::NoDevice),
        };
        self.current_type = Some(ty);
        self.changes.send(());
        let started = device.open(&resolved).and_then(|()| {
            let started = device.start(Box::new(silence));
            started.inspect_err(|_| device.close())
        });
        if let Err(error) = started {
            return Err(error.into());
        }
        // What the device says it runs with, which may differ from what was asked.
        let setup = DeviceSetup::of(&*device);
        self.last = Some(Choice { ty, setup });
        self.device = Some(device);
        Ok(())
    }

    fn close(&mut self) {
        if let Some(device) = self.device.take() {
            drop(stopped_and_closed(device));
            self.changes.send(());
        }
    }

    /// The type that lists the device `id`, looking at the current type first.
    fn type_of(&self, id: &DeviceId) -> Option<usize> {
        let has = |&ty: &usize| self.types[ty].devices().iter().any(|d| d.id() == id);
        let all = 0..self.types.len();
        self.current_type
            .filter(has)
            .or_else(|| all.into_iter().find(has))
    }
}

/// Keeps the device running until callbacks can be registered (the next increments).
fn silence(_: AudioBlock<'_, f32>, _: AudioBlockMut<'_, f32>, _: &mut DeviceRtCtx<'_>) {}

fn stopped_and_closed(mut device: Box<dyn AudioDevice>) -> Box<dyn AudioDevice> {
    drop(device.stop());
    device.close();
    device
}

impl AudioDeviceManager {
    /// A manager without device types, whose loop is the one `sender` posts to.
    ///
    /// # Panics
    /// If `mt` belongs to another loop than `sender`.
    /// ```
    /// use syrp_devices::AudioDeviceManager;
    /// use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let lp = ManualLoop::new();
    /// let manager = lp.with_token(|mt| AudioDeviceManager::new(mt, lp.task_sender()));
    /// ```
    #[must_use]
    pub fn new(_mt: &MessageThread<'_>, sender: TaskSender) -> Self {
        assert!(
            sender.is_message_thread(),
            "a device manager lives on its own loop's message thread"
        );
        let changes = Arc::new(ChangeBroadcaster::new(sender));
        let shared = Rc::new(Shared {
            state: RefCell::new(State {
                types: Vec::new(),
                current_type: None,
                device: None,
                needed: (0, 0),
                last: None,
                changes: Arc::clone(&changes),
            }),
        });
        AudioDeviceManager { shared, changes }
    }

    /// Registers a backend.
    ///
    /// # Errors
    /// [`DevicesError::DuplicateDeviceType`] if a type with the same name is registered.
    /// ```
    /// use syrp_device_api::fake::FakeAudioDeviceType;
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// manager.add_device_type(mt, Box::new(FakeAudioDeviceType::new()))?;
    /// assert_eq!(manager.device_types(mt)[0].name(), "Fake");
    /// # Ok::<(), syrp_devices::DevicesError>(()) }).unwrap();
    /// ```
    #[doc(alias = "addAudioDeviceType")]
    pub fn add_device_type(
        &mut self,
        _mt: &MessageThread<'_>,
        device_type: Box<dyn AudioDeviceType>,
    ) -> Result<(), DevicesError> {
        self.shared.edit(|state| {
            if state.types.iter().any(|t| t.name() == device_type.name()) {
                let name = device_type.name().to_owned();
                return Err(DevicesError::DuplicateDeviceType { name });
            }
            state.types.push(device_type);
            Ok(())
        })
    }

    /// The registered types, in the order they were added. Use it to list devices.
    ///
    /// The manager cannot be changed while the returned guard is held.
    /// ```
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// for device_type in manager.device_types(mt).iter() {
    ///     println!("{}: {:?}", device_type.name(), device_type.devices());
    /// }
    /// # });
    /// ```
    #[doc(alias = "getAvailableDeviceTypes")]
    #[must_use]
    pub fn device_types(&self, _mt: &MessageThread<'_>) -> Ref<'_, [Box<dyn AudioDeviceType>]> {
        Ref::map(self.shared.state.borrow(), |state| &*state.types)
    }

    /// The type devices are opened from, or `None` before one has been opened or set.
    /// ```
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// assert!(manager.current_device_type(mt).is_none());
    /// # });
    /// ```
    #[doc(alias = "getCurrentAudioDeviceType")]
    #[doc(alias = "getCurrentDeviceTypeObject")]
    #[must_use]
    pub fn current_device_type(
        &self,
        _mt: &MessageThread<'_>,
    ) -> Option<Ref<'_, dyn AudioDeviceType>> {
        Ref::filter_map(self.shared.state.borrow(), |state| {
            state.current_type.map(|ty| &*state.types[ty])
        })
        .ok()
    }

    /// The device, sample rate, buffer size and channels in use, or [`DeviceSetup::default`] if
    /// no device is open. To change one setting, change it in this and pass it to
    /// [`set_audio_device_setup`](Self::set_audio_device_setup).
    /// ```
    /// # use syrp_devices::{AudioDeviceManager, DeviceSetup};
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// assert_eq!(manager.audio_device_setup(mt), DeviceSetup::default());
    /// # });
    /// ```
    #[doc(alias = "getAudioDeviceSetup")]
    #[must_use]
    pub fn audio_device_setup(&self, _mt: &MessageThread<'_>) -> DeviceSetup {
        let state = self.shared.state.borrow();
        state
            .device
            .as_deref()
            .map(DeviceSetup::of)
            .unwrap_or_default()
    }

    /// Changes the device or its settings. The device must belong to the current type, or, if
    /// no type is current yet, to any. If nothing would change, the device just goes on. A setup
    /// without a device closes the current one.
    ///
    /// `treat_as_chosen` says whether the user asked for this, as opposed to a temporary or
    /// default device. Nothing depends on it yet; hot-plugging and saved state will.
    ///
    /// # Errors
    /// The backend's error. If the device does not exist or does not offer the settings, the
    /// current device plays on. If opening it fails later, no device is open, and
    /// [`restart_last_audio_device`](Self::restart_last_audio_device) goes back to the last one.
    /// ```
    /// use syrp_device_api::fake::{FakeAudioDeviceType, FakeAudioSpec};
    /// # use syrp_device_api::DeviceId;
    /// # use syrp_devices::{AudioDeviceManager, DeviceSetup};
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// # let backend = FakeAudioDeviceType::new();
    /// # backend.add_device(FakeAudioSpec::new("Built-in", 0, 2));
    /// # manager.add_device_type(mt, Box::new(backend))?;
    /// let setup = DeviceSetup::new(DeviceId::new("fake:Built-in"));
    /// manager.set_audio_device_setup(mt, &setup, true)?;
    /// let setup = manager.audio_device_setup(mt).with_buffer_size(64);
    /// manager.set_audio_device_setup(mt, &setup, true)?;
    /// assert_eq!(manager.audio_device_setup(mt).buffer_size(), 64);
    /// # Ok::<(), syrp_devices::DevicesError>(()) }).unwrap();
    /// ```
    #[doc(alias = "setAudioDeviceSetup")]
    pub fn set_audio_device_setup(
        &mut self,
        _mt: &MessageThread<'_>,
        setup: &DeviceSetup,
        _treat_as_chosen: bool,
    ) -> Result<(), DevicesError> {
        self.shared.edit(|state| {
            let owner = |state: &State| setup.device().and_then(|id| state.type_of(id));
            let ty = state.current_type.or_else(|| owner(state));
            let first = (!state.types.is_empty()).then_some(0);
            let ty = ty.or(first).ok_or(DevicesError::NoDevice)?;
            state.open(ty, setup)
        })
    }

    /// The open device, for its channel names, latencies and the settings it offers. The
    /// manager cannot be changed while the returned guard is held.
    /// ```
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// assert!(manager.current_device(mt).is_none());
    /// # });
    /// ```
    #[doc(alias = "getCurrentAudioDevice")]
    #[must_use]
    pub fn current_device(&self, _mt: &MessageThread<'_>) -> Option<Ref<'_, dyn AudioDevice>> {
        Ref::filter_map(self.shared.state.borrow(), |s| s.device.as_deref()).ok()
    }

    /// Closes the device, if one is open.
    /// ```
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// manager.close_audio_device(mt);
    /// assert!(manager.current_device(mt).is_none());
    /// # });
    /// ```
    #[doc(alias = "closeAudioDevice")]
    pub fn close_audio_device(&mut self, _mt: &MessageThread<'_>) {
        self.shared.edit(State::close);
    }

    /// Opens the device that was open last again, with the same settings. Does nothing if a
    /// device is open.
    ///
    /// # Errors
    /// [`DevicesError::NoDevice`] if no device has been open, or the backend's error.
    /// ```
    /// # use syrp_devices::{AudioDeviceManager, DevicesError};
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// assert_eq!(manager.restart_last_audio_device(mt), Err(DevicesError::NoDevice));
    /// # });
    /// ```
    #[doc(alias = "restartLastAudioDevice")]
    pub fn restart_last_audio_device(
        &mut self,
        _mt: &MessageThread<'_>,
    ) -> Result<(), DevicesError> {
        self.shared.edit(|state| {
            if state.device.is_some() {
                return Ok(());
            }
            let last = state.last.clone().ok_or(DevicesError::NoDevice)?;
            state.open(last.ty, &last.setup)
        })
    }

    /// Calls `listener` on the message thread after the device or its settings changed, until the returned [`Subscription`] is dropped. Several changes in a row
    /// are reported once.
    /// ```
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// let _subscription = manager.add_change_listener(mt, |_mt| println!("audio settings changed"));
    /// # });
    /// ```
    #[doc(alias = "addChangeListener")]
    pub fn add_change_listener(
        &self,
        mt: &MessageThread<'_>,
        mut listener: impl FnMut(&MessageThread<'_>) + 'static,
    ) -> Subscription {
        self.changes.subscribe(mt, move |mt, ()| listener(mt))
    }
}

impl Drop for AudioDeviceManager {
    fn drop(&mut self) {
        if let Some(device) = self.shared.state.borrow_mut().device.take() {
            drop(stopped_and_closed(device));
        }
    }
}

impl fmt::Debug for AudioDeviceManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AudioDeviceManager").finish_non_exhaustive()
    }
}
