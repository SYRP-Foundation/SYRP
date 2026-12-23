// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`AudioDeviceManager`].

use std::cell::{Ref, RefCell};
use std::collections::VecDeque;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use syrp_device_api::{
    AudioCallback, AudioDevice, AudioDeviceType, DeviceChange, DeviceChangeNotifier, DeviceId,
};
use syrp_events::{Broadcaster, ChangeBroadcaster, Subscription};
use syrp_loop_api::{MessageThread, TaskSender};
use syrp_var::XmlElement;

use crate::midi::Midi;
use crate::mixer::{CallbackId, Mixer};
use crate::saved::{Choice, SavedState};
use crate::{DeviceSetup, DevicesError, LevelMeter, wildcard};

/// Opens an audio device, keeps the app's callbacks running on it, and follows it through
/// changes of settings and hot-plugging.
///
/// An app has one manager for its lifetime. It registers the platform's backends with
/// [`add_device_type`](Self::add_device_type), calls [`initialise`](Self::initialise), and adds
/// its callbacks. The callbacks stay registered when the device is changed, closed or
/// unplugged: each time they are told that audio stops and starts again.
///
/// If the open device is unplugged, the manager goes on with the default device of the same
/// type, and with the same settings as far as that device has them. If there is no other device,
/// none is open. If the unplugged device was the one the user chose (see
/// [`set_audio_device_setup`](Self::set_audio_device_setup)), the manager opens it again when it
/// comes back.
///
/// The manager lives on the message thread. Dropping it closes the device. A device that goes
/// while a guard from [`current_device`](Self::current_device) is held, in a loop that runs
/// inside the caller's, still shows as open until the manager is changed next.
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
///     manager.initialise(mt, 0, 2, None, true, None, None)?;
///     let setup = manager.audio_device_setup(mt);
///     assert_eq!(setup.device().map(|id| id.as_str()), Some("fake:Interface"));
///     Ok::<(), syrp_devices::DevicesError>(())
/// })?;
/// # Ok::<(), syrp_devices::DevicesError>(())
/// ```
pub struct AudioDeviceManager {
    pub(crate) shared: Rc<Shared>,
    /// Tells listeners that a setting or the list of devices changed.
    changes: Arc<ChangeBroadcaster>,
    /// Brings the backends' hot-plug changes to `shared`.
    hot_plug: Arc<Broadcaster<(Source, DeviceChange)>>,
    sender: TaskSender,
    _hot_plug: Subscription,
}

/// Which backend a hot-plug change comes from: an index into the types of its kind.
#[derive(Clone, Copy)]
pub(crate) enum Source {
    Audio(usize),
    Midi(usize),
}

/// What the manager's methods and the hot-plug listener both reach.
pub(crate) struct Shared {
    pub(crate) state: RefCell<State>,
    /// Hot-plug changes that arrived while `state` was borrowed.
    unhandled: RefCell<VecDeque<(Source, DeviceChange)>>,
}

impl Shared {
    pub(crate) fn edit<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let mut state = self.state.borrow_mut();
        self.catch_up(&mut state);
        f(&mut state)
    }

    fn catch_up(&self, state: &mut State) {
        let next = || self.unhandled.borrow_mut().pop_front();
        while let Some((source, change)) = next() {
            match source {
                Source::Audio(ty) => state.hot_plug(ty, &change),
                Source::Midi(ty) => state.midi.hot_plug(ty, &change),
            }
            state.changes.send(());
        }
    }
}

pub(crate) struct State {
    types: Vec<Box<dyn AudioDeviceType>>,
    /// Index into `types`.
    current_type: Option<usize>,
    /// Open and running, or `None`.
    device: Option<Box<dyn AudioDevice>>,
    /// How many input and output channels the app asked for.
    needed: (u32, u32),
    /// What was opened last, for restarting.
    last: Option<Choice>,
    /// What the user chose last, in this run or an earlier one.
    pub(crate) chosen: Option<Choice>,
    /// The chosen device should be open but is not there, so it is opened when it comes back.
    chosen_is_missing: bool,
    mixer: Arc<Mixer>,
    pub(crate) midi: Midi,
    pub(crate) changes: Arc<ChangeBroadcaster>,
}

impl State {
    fn is_open(&self, ty: usize, id: &DeviceId) -> bool {
        let open = self.device.as_ref();
        self.current_type == Some(ty) && open.is_some_and(|d| d.info().id() == id)
    }

    fn is_chosen(&self, ty: usize, id: &DeviceId) -> bool {
        let chosen = self.chosen.as_ref();
        chosen.is_some_and(|c| c.ty == self.types[ty].name() && c.setup.device() == Some(id))
    }

    fn type_named(&self, name: &str) -> Option<usize> {
        self.types.iter().position(|ty| ty.name() == name)
    }

    /// What is open, as a choice of the type `ty`.
    fn as_choice(&self, ty: usize) -> Choice {
        let device = self.device.as_deref();
        Choice {
            ty: self.types[ty].name().to_owned(),
            device_name: device.map_or("", |d| d.info().name()).to_owned(),
            setup: device.map(DeviceSetup::of).unwrap_or_default(),
        }
    }

    /// Opens and starts the device that `setup` names, in place of the current one. Nothing
    /// happens to the current one if the setup cannot work.
    fn open(&mut self, ty: usize, setup: &DeviceSetup) -> Result<(), DevicesError> {
        self.open_as(ty, setup, false)
    }

    /// As `open`. With `adapt`, settings that the device does not have get their defaults.
    fn open_as(&mut self, ty: usize, setup: &DeviceSetup, adapt: bool) -> Result<(), DevicesError> {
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
        let resolved = match adapt {
            true => setup.adapted_to(device).resolve(device, self.needed)?,
            false => setup.resolve(device, self.needed)?,
        };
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
            let started = device.start(self.mixer.engine());
            started.inspect_err(|_| device.close())
        });
        if let Err(error) = started {
            // It may have gone just now, before its hot-plug change got here.
            self.chosen_is_missing |= self.is_chosen(ty, id);
            return Err(error.into());
        }
        self.device = Some(device);
        // What the device says it runs with, which may differ from what was asked.
        self.last = Some(self.as_choice(ty));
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
                // Still missing if this was only its stand-in.
                self.chosen_is_missing |= self.is_chosen(ty, id);
                self.fall_back(ty, id);
            }
            // An attempt to open it has found out before.
            DeviceChange::Removed(id)
                if self.device.is_none() && self.chosen_is_missing && self.is_chosen(ty, id) =>
            {
                self.fall_back(ty, id);
            }
            DeviceChange::Added(id) if self.chosen_is_missing && self.is_chosen(ty, id) => {
                if let Some(Choice { setup, .. }) = self.chosen.clone() {
                    // On failure it stays missing, and the next arrival tries again.
                    self.chosen_is_missing = self.open(ty, &setup).is_err();
                }
            }
            _ => {}
        }
    }

    /// Goes on with the default device of `ty` in place of `gone`, with the same settings as far
    /// as it has them. If it cannot be opened, no device is open.
    fn fall_back(&mut self, ty: usize, gone: &DeviceId) {
        let devices = self.types[ty].devices().into_iter();
        let mut others = devices.map(|d| d.id().clone()).filter(|id| id != gone);
        let default = self.types[ty].default_device().filter(|id| id != gone);
        let Some(id) = default.or_else(|| others.next()) else {
            return;
        };
        let last = self.last.as_ref().map(|last| last.setup.clone());
        let setup = last.unwrap_or_default().with_device(Some(id));
        // The listeners hear of the unplugging in any case, and find no device open.
        let _ = self.open_as(ty, &setup, true);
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

    fn open_default(&mut self, preferred: Option<&str>) -> Result<(), DevicesError> {
        let (ty, id) = self
            .default_device(preferred)
            .ok_or(DevicesError::NoDevice)?;
        self.open(ty, &DeviceSetup::new(id))
    }

    /// Makes `choice` the user's choice and opens it. If it is missing, it is opened when it
    /// appears.
    fn restore(&mut self, mut choice: Choice) -> Result<(), DevicesError> {
        let ty = self.type_named(&choice.ty);
        if let (Some(ty), Some(id)) = (ty, choice.setup.device()) {
            let devices = self.types[ty].devices();
            let mut same_name = devices.iter().filter(|d| d.name() == choice.device_name);
            if let (false, Some(device), None) = (
                devices.iter().any(|d| d.id() == id),
                same_name.next(),
                same_name.next(),
            ) {
                choice.setup = choice.setup.with_device(Some(device.id().clone()));
            }
        }
        let Choice {
            ty: name, setup, ..
        } = choice.clone();
        (self.chosen, self.chosen_is_missing) = (Some(choice), true);
        let ty = ty.ok_or(DevicesError::UnknownDeviceType { name })?;
        if self.current_type != Some(ty) {
            self.close();
            self.current_type = Some(ty);
        }
        self.open(ty, &setup)?;
        self.chosen_is_missing = false;
        Ok(())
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
                mixer: Mixer::new(),
                midi: Midi::default(),
                changes: Arc::clone(&changes),
            }),
            unhandled: RefCell::default(),
        });
        let weak = Rc::downgrade(&shared);
        let subscription = hot_plug.subscribe(mt, move |_, change: &(Source, DeviceChange)| {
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

    /// Brings a backend's hot-plug changes here.
    pub(crate) fn notifier(&self, source: Source) -> DeviceChangeNotifier {
        let hot_plug = Arc::clone(&self.hot_plug);
        DeviceChangeNotifier::new(self.sender.clone(), move |mt, change| {
            hot_plug.send_now(mt, (source, change.clone()));
        })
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
            if state.type_named(device_type.name()).is_some() {
                let name = device_type.name().to_owned();
                return Err(DevicesError::DuplicateDeviceType { name });
            }
            let source = Source::Audio(state.types.len());
            device_type.set_change_notifier(Some(self.notifier(source)));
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
            let ty = state.type_named(name);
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

    /// Opens a device, with at most `inputs` input and `outputs` output channels, and starts the
    /// registered callbacks on it. Forgets which audio device the user chose before.
    ///
    /// - With a `saved_state` from [`create_state_xml`](Self::create_state_xml), opens the
    ///   device and settings in it, if any, and replaces the enabled MIDI inputs and the default
    ///   MIDI output with those in it. They count as chosen by the user. What is missing is
    ///   opened when it appears; a missing MIDI port is no error. Without a saved state, the
    ///   MIDI ports stay as they are.
    /// - Otherwise, with `preferred_setup`, opens that. A setup without a device means the default device.
    /// - Otherwise, with `preferred_device`, opens the first device whose name matches this
    ///   pattern (`*` is any run of characters, `?` any one, and case does not matter).
    /// - If neither is given, or no name matches, opens the default device of the current type,
    ///   or of the first type that has a device.
    ///
    /// With `select_default_on_failure`, the next in this list is opened when the saved device
    /// or `preferred_setup` cannot be, or when the saved state is malformed. That counts as success: compare
    /// [`audio_device_setup`](Self::audio_device_setup) to find out.
    ///
    /// # Errors
    /// [`DevicesError::NoDevice`] if there is nothing to open,
    /// [`DevicesError::UnknownDeviceType`] if the saved device's type is not registered,
    /// [`DevicesError::InvalidState`] if `saved_state` is malformed, or the backend's error. No
    /// device is open then.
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
    /// manager.initialise(mt, 2, 2, None, true, Some("usb*"), None)?;
    /// assert_eq!(manager.current_device(mt).unwrap().info().name(), "USB Interface");
    /// # Ok::<(), syrp_devices::DevicesError>(()) }).unwrap();
    /// ```
    pub fn initialise(
        &mut self,
        _mt: &MessageThread<'_>,
        inputs: u32,
        outputs: u32,
        saved_state: Option<&XmlElement>,
        select_default_on_failure: bool,
        preferred_device: Option<&str>,
        preferred_setup: Option<&DeviceSetup>,
    ) -> Result<(), DevicesError> {
        self.shared.edit(|state| {
            state.needed = (inputs, outputs);
            (state.chosen, state.chosen_is_missing) = (None, false);
            let saved = match saved_state.map(SavedState::from_xml) {
                Some(Ok(saved)) => {
                    state.midi.restore(saved.midi_inputs, saved.midi_output);
                    state.changes.send(());
                    saved.audio.map(|choice| state.restore(choice))
                }
                Some(Err(error)) => Some(Err(error)),
                None => None,
            };
            let mut result = match (saved, preferred_setup) {
                (Some(Err(error)), _) if !select_default_on_failure => Err(error),
                (Some(Ok(())), _) => Ok(()),
                (_, Some(setup)) => state.open_preferred(setup),
                (_, None) => state.open_default(preferred_device),
            };
            if result.is_err() && preferred_setup.is_some() && select_default_on_failure {
                result = state.open_default(None);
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
    /// no type is current yet, to any. The registered callbacks are stopped and then started
    /// with the new settings; if nothing would change, they just go on. A setup without a
    /// device closes the current one.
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
    /// manager.initialise(mt, 0, 2, None, true, None, None)?;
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
                state.chosen = Some(state.as_choice(ty));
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

    /// Closes the device, if one is open. The callbacks stay registered.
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
            let ty = state.type_named(&last.ty).ok_or(DevicesError::NoDevice)?;
            state.open(ty, &last.setup)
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

    /// Registers a callback, which runs on whatever device is open, now or later. If a device
    /// is running, the callback's `about_to_start` is called before this returns.
    ///
    /// All callbacks get the same input, and their outputs are added up.
    /// ```
    /// use syrp_audio_api::{AudioBlock, AudioBlockMut};
    /// use syrp_device_api::DeviceRtCtx;
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// let id = manager.add_audio_callback(
    ///     mt,
    ///     Box::new(|_: AudioBlock<'_, f32>, mut out: AudioBlockMut<'_, f32>, _: &mut DeviceRtCtx<'_>| {
    ///         out.fill(0.1);
    ///     }),
    /// );
    /// assert!(manager.remove_audio_callback(mt, id).is_some());
    /// # });
    /// ```
    #[doc(alias = "addAudioCallback")]
    pub fn add_audio_callback(
        &mut self,
        _mt: &MessageThread<'_>,
        callback: Box<dyn AudioCallback>,
    ) -> CallbackId {
        self.shared.edit(|state| state.mixer.add(callback))
    }

    /// Removes a callback and gives it back, or `None` if `id` is not registered. If a device
    /// is running, the callback's `stopped` is called before this returns. Waits for the
    /// audio thread to finish the callback's current block, if it is in one.
    /// ```
    /// # use syrp_audio_api::{AudioBlock, AudioBlockMut};
    /// # use syrp_device_api::DeviceRtCtx;
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// # let id = manager.add_audio_callback(mt, Box::new(
    /// #     |_: AudioBlock<'_, f32>, _: AudioBlockMut<'_, f32>, _: &mut DeviceRtCtx<'_>| {}));
    /// assert!(manager.remove_audio_callback(mt, id).is_some());
    /// assert!(manager.remove_audio_callback(mt, id).is_none());
    /// # });
    /// ```
    #[doc(alias = "removeAudioCallback")]
    pub fn remove_audio_callback(
        &mut self,
        _mt: &MessageThread<'_>,
        id: CallbackId,
    ) -> Option<Box<dyn AudioCallback>> {
        self.shared.edit(|state| state.mixer.remove(id))
    }

    /// The share of the available time that the callbacks use, from 0 to 1, and 0 while no
    /// device runs. It is the time spent on a block over the block's duration, smoothed so that
    /// it goes about two thirds of the way to a new value in 0.3 seconds.
    /// ```
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// assert_eq!(manager.cpu_usage(mt), 0.0);
    /// # });
    /// ```
    #[doc(alias = "getCpuUsage")]
    #[must_use]
    pub fn cpu_usage(&self, _mt: &MessageThread<'_>) -> f64 {
        self.shared.state.borrow().mixer.monitor.cpu_usage()
    }

    /// How many times the open device ran out of data or lost input since it was opened, and 0
    /// if none is open. If the backend cannot tell, this counts the blocks whose callbacks took
    /// longer than the block lasts.
    /// ```
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// assert_eq!(manager.xrun_count(mt), 0);
    /// # });
    /// ```
    #[doc(alias = "getXRunCount")]
    #[must_use]
    pub fn xrun_count(&self, _mt: &MessageThread<'_>) -> u64 {
        let state = self.shared.state.borrow();
        let native = state.device.as_ref().and_then(|d| d.xrun_count());
        native.unwrap_or_else(|| state.mixer.monitor.overruns())
    }

    /// A meter for what the device records.
    /// ```
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// let meter = manager.input_level(mt);
    /// # });
    /// ```
    #[doc(alias = "getInputLevelGetter")]
    #[must_use]
    pub fn input_level(&self, _mt: &MessageThread<'_>) -> LevelMeter {
        self.shared.state.borrow().mixer.monitor.input_level()
    }

    /// A meter for what the device plays: all callbacks together, and the test sound.
    /// ```
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// let meter = manager.output_level(mt);
    /// # });
    /// ```
    #[doc(alias = "getOutputLevelGetter")]
    #[must_use]
    pub fn output_level(&self, _mt: &MessageThread<'_>) -> LevelMeter {
        self.shared.state.borrow().mixer.monitor.output_level()
    }

    /// Plays a beep on every output channel, on top of the callbacks: half a second of a 440 Hz
    /// sine at a quarter of full scale. Does nothing if no device is open.
    /// ```
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// manager.play_test_sound(mt);
    /// # });
    /// ```
    #[doc(alias = "playTestSound")]
    pub fn play_test_sound(&mut self, _mt: &MessageThread<'_>) {
        self.shared
            .edit(|state| state.mixer.monitor.request_test_sound());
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
        state.midi.shut_down();
    }
}

impl fmt::Debug for AudioDeviceManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AudioDeviceManager").finish_non_exhaustive()
    }
}
