// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`AudioDeviceManager`].

use std::cell::{Ref, RefCell};
use std::collections::VecDeque;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_device_api::{
    AudioDevice, AudioDeviceType, DeviceChange, DeviceChangeNotifier, DeviceId, DeviceRtCtx,
};
use syrp_events::{Broadcaster, ChangeBroadcaster, Subscription};
use syrp_loop_api::{MessageThread, TaskSender};

use crate::{DeviceSetup, DevicesError, wildcard};

/// Opens an audio device and follows it through changes of settings and hot-plugging.
///
/// An app has one manager for its lifetime. It registers the platform's backends with
/// [`add_device_type`](Self::add_device_type) and calls [`initialise`](Self::initialise).
///
/// If the open device is unplugged, the manager closes it. If it was the one the user chose
/// (see [`set_audio_device_setup`](Self::set_audio_device_setup)), the manager opens it again
/// when it comes back.
///
/// The manager lives on the message thread. Dropping it closes the device.
///
/// ```
/// use syrp_device_api::fake::{FakeAudioDeviceType, FakeAudioSpec};
/// use syrp_devices::AudioDeviceManager;
/// use syrp_loop_api::{ManualLoop, MessageLoop};
/// let backend = FakeAudioDeviceType::new();
/// backend.add_device(FakeAudioSpec::new("Interface", 2, 2));
///
/// let lp = ManualLoop::new();
/// lp.with_token(|mt| {
///     let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
///     manager.add_device_type(mt, Box::new(backend))?;
///     manager.initialise(mt, 0, 2, true, None, None)?;
///     let setup = manager.audio_device_setup(mt);
///     assert_eq!(setup.device().map(|id| id.as_str()), Some("fake:Interface"));
///     Ok::<(), syrp_devices::DevicesError>(())
/// })?;
/// # Ok::<(), syrp_devices::DevicesError>(())
/// ```
pub struct AudioDeviceManager {
    shared: Rc<Shared>,
    /// Tells listeners that a setting or the list of devices changed.
    changes: Arc<ChangeBroadcaster>,
    /// Brings the backends' hot-plug changes to `shared`, with the index of the type.
    hot_plug: Arc<Broadcaster<(usize, DeviceChange)>>,
    sender: TaskSender,
    _hot_plug: Subscription,
}

/// What the manager's methods and the hot-plug listener both reach.
struct Shared {
    state: RefCell<State>,
    /// Hot-plug changes that arrived while `state` was borrowed.
    unhandled: RefCell<VecDeque<(usize, DeviceChange)>>,
}

impl Shared {
    fn edit<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let mut state = self.state.borrow_mut();
        self.catch_up(&mut state);
        f(&mut state)
    }

    fn catch_up(&self, state: &mut State) {
        let next = || self.unhandled.borrow_mut().pop_front();
        while let Some((ty, change)) = next() {
            state.hot_plug(ty, &change);
        }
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
    /// What the user chose last.
    chosen: Option<Choice>,
    /// The chosen device was open and got unplugged, so it is reopened when it comes back.
    chosen_is_missing: bool,
    changes: Arc<ChangeBroadcaster>,
}

impl State {
    fn is_open(&self, ty: usize, id: &DeviceId) -> bool {
        let open = self.device.as_ref();
        self.current_type == Some(ty) && open.is_some_and(|d| d.info().id() == id)
    }

    fn is_chosen(&self, ty: usize, id: &DeviceId) -> bool {
        let chosen = self.chosen.as_ref();
        chosen.is_some_and(|c| c.ty == ty && c.setup.device() == Some(id))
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
            // It may have gone just now, before its hot-plug change got here.
            self.chosen_is_missing |= self.is_chosen(ty, id);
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

    fn hot_plug(&mut self, ty: usize, change: &DeviceChange) {
        match change {
            DeviceChange::Removed(id) if self.is_open(ty, id) => {
                self.close();
                self.chosen_is_missing = self.is_chosen(ty, id);
            }
            DeviceChange::Added(id) if self.chosen_is_missing && self.is_chosen(ty, id) => {
                if let Some(Choice { setup, .. }) = self.chosen.clone() {
                    // On failure it stays missing, and the next arrival tries again.
                    self.chosen_is_missing = self.open(ty, &setup).is_err();
                }
            }
            _ => {}
        }
        self.changes.send(());
    }

    /// The device `initialise` opens when nothing else is asked for: the one whose name matches
    /// `preferred`, or else the default device of the current type, or else of the first type
    /// that has any device.
    fn default_device(&self, preferred: Option<&str>) -> Option<(usize, DeviceId)> {
        let others = (0..self.types.len()).filter(|&i| Some(i) != self.current_type);
        let order: Vec<usize> = self.current_type.into_iter().chain(others).collect();
        let named = |&ty: &usize| {
            let devices = self.types[ty].devices().into_iter();
            let mut found =
                devices.filter(|d| wildcard::matches(preferred.unwrap_or(""), d.name()));
            found.next().map(|d| (ty, d.id().clone()))
        };
        let default = |&ty: &usize| {
            let first = || self.types[ty].devices().first().map(|d| d.id().clone());
            let id = self.types[ty].default_device().or_else(first);
            id.map(|id| (ty, id))
        };
        let preferred = preferred.and_then(|_| order.iter().find_map(named));
        preferred.or_else(|| order.iter().find_map(default))
    }

    /// The type that lists the device `id`, looking at the current type first.
    fn type_of(&self, id: &DeviceId) -> Option<usize> {
        let has = |&ty: &usize| self.types[ty].devices().iter().any(|d| d.id() == id);
        let all = 0..self.types.len();
        self.current_type
            .filter(has)
            .or_else(|| all.into_iter().find(has))
    }

    fn open_preferred(&mut self, setup: &DeviceSetup) -> Result<(), DevicesError> {
        let (ty, setup) = match setup.device() {
            Some(id) => {
                let ty = self
                    .type_of(id)
                    .ok_or(syrp_device_api::DeviceError::NotFound)?;
                (ty, setup.clone())
            }
            None => {
                let (ty, id) = self.default_device(None).ok_or(DevicesError::NoDevice)?;
                (ty, setup.clone().with_device(Some(id)))
            }
        };
        self.open(ty, &setup)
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
    pub fn new(mt: &MessageThread<'_>, sender: TaskSender) -> Self {
        assert!(
            sender.is_message_thread(),
            "a device manager lives on its own loop's message thread"
        );
        let changes = Arc::new(ChangeBroadcaster::new(sender.clone()));
        let hot_plug = Arc::new(Broadcaster::new(sender.clone()));
        let shared = Rc::new(Shared {
            state: RefCell::new(State {
                types: Vec::new(),
                current_type: None,
                device: None,
                needed: (0, 0),
                last: None,
                chosen: None,
                chosen_is_missing: false,
                changes: Arc::clone(&changes),
            }),
            unhandled: RefCell::default(),
        });
        let weak = Rc::downgrade(&shared);
        let subscription = hot_plug.subscribe(mt, move |_, change: &(usize, DeviceChange)| {
            let Some(shared) = weak.upgrade() else { return };
            shared.unhandled.borrow_mut().push_back(change.clone());
            // Busy only if this runs inside a loop that the holder of `current_device` spins;
            // the next change to the manager then catches up.
            if let Ok(mut state) = shared.state.try_borrow_mut() {
                shared.catch_up(&mut state);
            }
        });
        AudioDeviceManager {
            shared,
            changes,
            hot_plug,
            sender,
            _hot_plug: subscription,
        }
    }

    /// Registers a backend. The manager follows its hot-plug changes from now on, through the
    /// backend's [`DeviceChangeNotifier`], which it takes over.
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
            let (ty, hot_plug) = (state.types.len(), Arc::clone(&self.hot_plug));
            device_type.set_change_notifier(Some(DeviceChangeNotifier::new(
                self.sender.clone(),
                move |mt, change| hot_plug.send_now(mt, (ty, change.clone())),
            )));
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

    /// Switches to the type called `name`. If a device is open, it is closed, and the new
    /// type's default device is opened with its default settings; if the new type has no
    /// device, none is open afterwards. With `treat_as_chosen`, that device counts as the
    /// user's choice.
    ///
    /// # Errors
    /// [`DevicesError::UnknownDeviceType`], which changes nothing, or the backend's error from
    /// opening the default device.
    /// ```
    /// use syrp_device_api::fake::FakeAudioDeviceType;
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// manager.add_device_type(mt, Box::new(FakeAudioDeviceType::new()))?;
    /// manager.set_current_device_type(mt, "Fake", true)?;
    /// assert!(manager.set_current_device_type(mt, "ASIO", true).is_err());
    /// # Ok::<(), syrp_devices::DevicesError>(()) }).unwrap();
    /// ```
    #[doc(alias = "setCurrentAudioDeviceType")]
    pub fn set_current_device_type(
        &mut self,
        _mt: &MessageThread<'_>,
        name: &str,
        treat_as_chosen: bool,
    ) -> Result<(), DevicesError> {
        self.shared.edit(|state| {
            let ty = state.types.iter().position(|t| t.name() == name);
            let ty = ty.ok_or_else(|| DevicesError::UnknownDeviceType { name: name.into() })?;
            if state.current_type == Some(ty) {
                return Ok(());
            }
            let was_open = state.device.is_some();
            state.close();
            state.current_type = Some(ty);
            state.changes.send(());
            if !was_open {
                return Ok(());
            }
            let Some((ty, id)) = state.default_device(None).filter(|(found, _)| *found == ty)
            else {
                return Ok(());
            };
            state.open(ty, &DeviceSetup::new(id))?;
            if treat_as_chosen {
                (state.chosen, state.chosen_is_missing) = (state.last.clone(), false);
            }
            Ok(())
        })
    }

    /// Opens a device, with at most `inputs` input and `outputs` output channels. Forgets what
    /// the user chose before.
    ///
    /// - With `preferred_setup`, opens that. A setup without a device means the default device.
    /// - Otherwise, with `preferred_device`, opens the first device whose name matches this
    ///   pattern (`*` is any run of characters, `?` any one, and case does not matter).
    /// - If neither is given, or no name matches, opens the default device of the current type,
    ///   or of the first type that has a device.
    ///
    /// With `select_default_on_failure`, the default device is opened when `preferred_setup`
    /// cannot be. That counts as success: compare
    /// [`audio_device_setup`](Self::audio_device_setup) to find out.
    ///
    /// # Errors
    /// [`DevicesError::NoDevice`] if there is nothing to open, or the backend's error. No device
    /// is open then.
    /// ```
    /// use syrp_device_api::fake::{FakeAudioDeviceType, FakeAudioSpec};
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// let backend = FakeAudioDeviceType::new();
    /// backend.add_device(FakeAudioSpec::new("Built-in", 0, 2));
    /// backend.add_device(FakeAudioSpec::new("USB Interface", 8, 8));
    /// manager.add_device_type(mt, Box::new(backend))?;
    /// manager.initialise(mt, 2, 2, true, Some("usb*"), None)?;
    /// assert_eq!(manager.current_device(mt).unwrap().info().name(), "USB Interface");
    /// # Ok::<(), syrp_devices::DevicesError>(()) }).unwrap();
    /// ```
    pub fn initialise(
        &mut self,
        _mt: &MessageThread<'_>,
        inputs: u32,
        outputs: u32,
        select_default_on_failure: bool,
        preferred_device: Option<&str>,
        preferred_setup: Option<&DeviceSetup>,
    ) -> Result<(), DevicesError> {
        self.shared.edit(|state| {
            state.needed = (inputs, outputs);
            (state.chosen, state.chosen_is_missing) = (None, false);
            let default = |state: &mut State, name| {
                let (ty, id) = state.default_device(name).ok_or(DevicesError::NoDevice)?;
                state.open(ty, &DeviceSetup::new(id))
            };
            let mut result = match preferred_setup {
                Some(setup) => state.open_preferred(setup),
                None => default(state, preferred_device),
            };
            if result.is_err() && preferred_setup.is_some() && select_default_on_failure {
                result = default(state, None);
            }
            if result.is_err() {
                state.close();
            }
            result
        })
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
    /// With `treat_as_chosen`, the settings become the user's choice if the device opens: this
    /// is the device that is reopened when it comes back after being unplugged.
    ///
    /// # Errors
    /// The backend's error. If the device does not exist or does not offer the settings, the
    /// current device plays on. If opening it fails later, no device is open, and
    /// [`restart_last_audio_device`](Self::restart_last_audio_device) goes back to the last one.
    /// ```
    /// use syrp_device_api::fake::{FakeAudioDeviceType, FakeAudioSpec};
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// # let backend = FakeAudioDeviceType::new();
    /// # backend.add_device(FakeAudioSpec::new("Built-in", 0, 2));
    /// # manager.add_device_type(mt, Box::new(backend))?;
    /// manager.initialise(mt, 0, 2, true, None, None)?;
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
        treat_as_chosen: bool,
    ) -> Result<(), DevicesError> {
        self.shared.edit(|state| {
            let owner = |state: &State| setup.device().and_then(|id| state.type_of(id));
            let ty = state.current_type.or_else(|| owner(state));
            let first = (!state.types.is_empty()).then_some(0);
            let ty = ty.or(first).ok_or(DevicesError::NoDevice)?;
            state.open(ty, setup)?;
            if treat_as_chosen {
                let setup = state
                    .device
                    .as_deref()
                    .map(DeviceSetup::of)
                    .unwrap_or_default();
                state.chosen = Some(Choice { ty, setup });
                state.chosen_is_missing = false;
            }
            Ok(())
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
        self.shared.edit(|state| {
            state.close();
            state.chosen_is_missing = false; // closed on purpose
        });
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

    /// Calls `listener` on the message thread after the device, its settings or the list of
    /// devices changed, until the returned [`Subscription`] is dropped. Several changes in a row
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
        let mut state = self.shared.state.borrow_mut();
        for device_type in &state.types {
            device_type.set_change_notifier(None);
        }
        if let Some(device) = state.device.take() {
            drop(stopped_and_closed(device));
        }
    }
}

impl fmt::Debug for AudioDeviceManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AudioDeviceManager").finish_non_exhaustive()
    }
}
