// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! MIDI ports of the [`AudioDeviceManager`]: enabled inputs, their callbacks and the default
//! output.

use std::cell::{Ref, RefMut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use syrp_device_api::{
    DeviceChange, DeviceError, DeviceId, MidiDeviceType, MidiInput, MidiInputCallback, MidiOutput,
};
use syrp_loop_api::MessageThread;
use syrp_midi::MidiMessage;

use crate::manager::{AudioDeviceManager, Source};

/// Identifies a callback registered with
/// [`add_midi_input_device_callback`](AudioDeviceManager::add_midi_input_device_callback). No
/// two registrations in a process share an id.
/// ```
/// # use syrp_devices::AudioDeviceManager;
/// # use syrp_loop_api::{ManualLoop, MessageLoop};
/// use syrp_midi::MidiMessage;
/// # let lp = ManualLoop::new();
/// # lp.with_token(|mt| {
/// # let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
/// let a = manager.add_midi_input_device_callback(mt, None, Box::new(|_: &MidiMessage| {}));
/// let b = manager.add_midi_input_device_callback(mt, None, Box::new(|_: &MidiMessage| {}));
/// assert_ne!(a, b);
/// # });
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MidiCallbackId(u64);

/// A registered callback, and the one input it wants to hear, or `None` for all.
struct Route {
    id: MidiCallbackId,
    input: Option<DeviceId>,
    callback: Box<dyn MidiInputCallback>,
}

/// Shared with the backends' MIDI threads, which hold the lock while they run the callbacks. So
/// never open, stop or drop a port under the lock: that may wait for its thread.
type Routes = Mutex<Vec<Route>>;

/// Everything stays consistent if a callback panics under the lock, so poisoning is ignored.
fn lock(routes: &Routes) -> MutexGuard<'_, Vec<Route>> {
    routes.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The callback of one open input.
struct Forwarder {
    input: DeviceId,
    routes: Arc<Routes>,
}

impl MidiInputCallback for Forwarder {
    fn message(&mut self, message: &MidiMessage) {
        for route in lock(&self.routes).iter_mut() {
            if route.input.as_ref().is_none_or(|id| *id == self.input) {
                route.callback.message(message);
            }
        }
    }
}

/// An open port and the index of its type.
struct Open<P: ?Sized> {
    ty: usize,
    id: DeviceId,
    port: Box<P>,
}

/// The manager's MIDI state.
#[derive(Default)]
pub(crate) struct Midi {
    types: Vec<Box<dyn MidiDeviceType>>,
    /// The inputs the app enabled, whether present or not.
    enabled: Vec<DeviceId>,
    inputs: Vec<Open<dyn MidiInput>>,
    routes: Arc<Routes>,
    /// The output the app selected, whether present or not.
    default_output: Option<DeviceId>,
    output: Option<Open<dyn MidiOutput>>,
}

impl Midi {
    fn is_open(&self, input: &DeviceId) -> bool {
        self.inputs.iter().any(|open| open.id == *input)
    }

    /// Opens and starts an input, unless it is open.
    fn open_input(&mut self, id: &DeviceId) -> Result<(), DeviceError> {
        if self.is_open(id) {
            return Ok(());
        }
        let lists = |ty: &dyn MidiDeviceType| ty.inputs().iter().any(|port| port.id() == id);
        let ty = self.types.iter().position(|ty| lists(&**ty));
        let ty = ty.ok_or(DeviceError::NotFound)?;
        let forwarder = Forwarder {
            input: id.clone(),
            routes: Arc::clone(&self.routes),
        };
        let mut port = self.types[ty].open_input(id, Box::new(forwarder))?;
        port.start()?;
        let id = id.clone();
        self.inputs.push(Open { ty, id, port });
        Ok(())
    }

    /// Opens the default output, unless it is open or none is selected.
    fn open_output(&mut self) -> Result<(), DeviceError> {
        let (Some(id), None) = (&self.default_output, &self.output) else {
            return Ok(());
        };
        let lists = |ty: &dyn MidiDeviceType| ty.outputs().iter().any(|port| port.id() == id);
        let ty = self.types.iter().position(|ty| lists(&**ty));
        let ty = ty.ok_or(DeviceError::NotFound)?;
        let port = self.types[ty].open_output(id)?;
        let id = id.clone();
        self.output = Some(Open { ty, id, port });
        Ok(())
    }

    /// Opens whatever is wanted and not open. A port that cannot be opened stays wanted, and is
    /// tried again when a port appears.
    fn open_wanted(&mut self) {
        for id in self.enabled.clone() {
            let _ = self.open_input(&id);
        }
        let _ = self.open_output();
    }

    /// The enabled inputs and the selected output, whether present or not.
    pub(crate) fn wanted(&self) -> (Vec<DeviceId>, Option<DeviceId>) {
        (self.enabled.clone(), self.default_output.clone())
    }

    /// Replaces the enabled inputs and the selected output. Those that stay are not reopened.
    pub(crate) fn restore(&mut self, inputs: Vec<DeviceId>, output: Option<DeviceId>) {
        self.close_input(|open| !inputs.contains(&open.id));
        self.enabled = inputs;
        self.output
            .take_if(|open| Some(&open.id) != output.as_ref());
        self.default_output = output;
        self.open_wanted();
    }

    fn close_input(&mut self, gone: impl Fn(&Open<dyn MidiInput>) -> bool) {
        for mut open in self.inputs.extract_if(.., |open| gone(open)) {
            open.port.stop();
        }
    }

    pub(crate) fn hot_plug(&mut self, ty: usize, change: &DeviceChange) {
        match change {
            DeviceChange::Removed(id) => {
                self.close_input(|open| open.ty == ty && open.id == *id);
                self.output.take_if(|open| open.ty == ty && open.id == *id);
            }
            DeviceChange::Added(_) => self.open_wanted(),
            _ => {}
        }
    }

    /// Closes every port and lets go of the backends, before the manager is dropped.
    pub(crate) fn shut_down(&mut self) {
        for device_type in &self.types {
            device_type.set_change_notifier(None);
        }
        self.close_input(|_| true);
        self.output = None;
    }
}

/// MIDI inputs and outputs.
impl AudioDeviceManager {
    /// Registers a MIDI backend, and opens the enabled inputs and the default output it has.
    /// The manager follows its hot-plug changes from now on, through the backend's
    /// [`DeviceChangeNotifier`](syrp_device_api::DeviceChangeNotifier), which it takes over.
    /// ```
    /// use syrp_device_api::fake::FakeMidiDeviceType;
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// manager.add_midi_device_type(mt, Box::new(FakeMidiDeviceType::new(&["Keys"], &[])));
    /// assert_eq!(manager.midi_device_types(mt)[0].inputs()[0].name(), "Keys");
    /// # });
    /// ```
    pub fn add_midi_device_type(
        &mut self,
        _mt: &MessageThread<'_>,
        device_type: Box<dyn MidiDeviceType>,
    ) {
        self.shared.edit(|state| {
            let ty = state.midi.types.len();
            device_type.set_change_notifier(Some(self.notifier(Source::Midi(ty))));
            state.midi.types.push(device_type);
            state.midi.open_wanted();
            state.changes.send(());
        });
    }

    /// The registered MIDI backends, in the order they were added. Use it to list ports. The
    /// manager cannot be changed while the returned guard is held.
    /// ```
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// for device_type in manager.midi_device_types(mt).iter() {
    ///     println!("{:?} {:?}", device_type.inputs(), device_type.outputs());
    /// }
    /// # });
    /// ```
    #[must_use]
    pub fn midi_device_types(&self, _mt: &MessageThread<'_>) -> Ref<'_, [Box<dyn MidiDeviceType>]> {
        Ref::map(self.shared.state.borrow(), |state| &*state.midi.types)
    }

    /// Enables or disables a MIDI input. The messages of enabled inputs go to the callbacks
    /// registered with
    /// [`add_midi_input_device_callback`](Self::add_midi_input_device_callback).
    ///
    /// An enabled input that is unplugged is opened again when it comes back.
    ///
    /// # Errors
    /// The backend's error, or [`DeviceError::NotFound`] if no backend lists the input. It is
    /// enabled all the same, and opened once it appears.
    /// ```
    /// use syrp_device_api::fake::FakeMidiDeviceType;
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// manager.add_midi_device_type(mt, Box::new(FakeMidiDeviceType::new(&["Keys"], &[])));
    /// let keys = manager.midi_device_types(mt)[0].inputs()[0].id().clone();
    /// manager.set_midi_input_device_enabled(mt, &keys, true)?;
    /// assert!(manager.is_midi_input_device_enabled(mt, &keys));
    /// # Ok::<(), syrp_device_api::DeviceError>(()) }).unwrap();
    /// ```
    #[doc(alias = "setMidiInputDeviceEnabled")]
    pub fn set_midi_input_device_enabled(
        &mut self,
        _mt: &MessageThread<'_>,
        id: &DeviceId,
        enabled: bool,
    ) -> Result<(), DeviceError> {
        self.shared.edit(|state| {
            let midi = &mut state.midi;
            if midi.enabled.contains(id) != enabled {
                state.changes.send(());
            }
            if enabled {
                if !midi.enabled.contains(id) {
                    midi.enabled.push(id.clone());
                }
                midi.open_input(id)
            } else {
                midi.enabled.retain(|other| other != id);
                midi.close_input(|open| open.id == *id);
                Ok(())
            }
        })
    }

    /// Whether the app has enabled this MIDI input and it is open. An enabled input that is not
    /// plugged in is not.
    /// ```
    /// use syrp_device_api::DeviceId;
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// assert!(!manager.is_midi_input_device_enabled(mt, &DeviceId::new("keys")));
    /// # });
    /// ```
    #[doc(alias = "isMidiInputDeviceEnabled")]
    #[must_use]
    pub fn is_midi_input_device_enabled(&self, _mt: &MessageThread<'_>, id: &DeviceId) -> bool {
        self.shared.state.borrow().midi.is_open(id)
    }

    /// Registers a callback for the messages of the enabled input `id`, or of every enabled
    /// input with `None`. The input does not have to be enabled or plugged in yet.
    ///
    /// The callback runs on the backend's MIDI thread. Callbacks run one at a time, so a slow
    /// one delays the others and [`remove`](Self::remove_midi_input_device_callback).
    /// ```
    /// use syrp_midi::MidiMessage;
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// let print = Box::new(|message: &MidiMessage| println!("{message:?}"));
    /// let id = manager.add_midi_input_device_callback(mt, None, print);
    /// assert!(manager.remove_midi_input_device_callback(mt, id).is_some());
    /// # });
    /// ```
    #[doc(alias = "addMidiInputDeviceCallback")]
    pub fn add_midi_input_device_callback(
        &mut self,
        _mt: &MessageThread<'_>,
        id: Option<&DeviceId>,
        callback: Box<dyn MidiInputCallback>,
    ) -> MidiCallbackId {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let route = Route {
            id: MidiCallbackId(NEXT_ID.fetch_add(1, Ordering::Relaxed)),
            input: id.cloned(),
            callback,
        };
        let id = route.id;
        self.shared
            .edit(|state| lock(&state.midi.routes).push(route));
        id
    }

    /// Removes a callback and gives it back, or `None` if `id` is not registered. Waits for a
    /// callback that is running, so afterwards this one is not called again.
    /// ```
    /// # use syrp_midi::MidiMessage;
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// let id = manager.add_midi_input_device_callback(mt, None, Box::new(|_: &MidiMessage| {}));
    /// assert!(manager.remove_midi_input_device_callback(mt, id).is_some());
    /// assert!(manager.remove_midi_input_device_callback(mt, id).is_none());
    /// # });
    /// ```
    #[doc(alias = "removeMidiInputDeviceCallback")]
    pub fn remove_midi_input_device_callback(
        &mut self,
        _mt: &MessageThread<'_>,
        id: MidiCallbackId,
    ) -> Option<Box<dyn MidiInputCallback>> {
        self.shared.edit(|state| {
            let mut routes = lock(&state.midi.routes);
            let index = routes.iter().position(|route| route.id == id)?;
            Some(routes.remove(index).callback)
        })
    }

    /// Selects and opens the MIDI output that [`default_midi_output`](Self::default_midi_output)
    /// lends, or none. It is opened again when it comes back after being unplugged.
    ///
    /// # Errors
    /// The backend's error, or [`DeviceError::NotFound`] if no backend lists the output. It is
    /// selected all the same, and opened once it appears.
    /// ```
    /// use syrp_device_api::fake::FakeMidiDeviceType;
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// manager.add_midi_device_type(mt, Box::new(FakeMidiDeviceType::new(&[], &["Synth"])));
    /// let synth = manager.midi_device_types(mt)[0].outputs()[0].id().clone();
    /// manager.set_default_midi_output_device(mt, Some(&synth))?;
    /// assert_eq!(manager.default_midi_output_id(mt), Some(synth));
    /// # Ok::<(), syrp_device_api::DeviceError>(()) }).unwrap();
    /// ```
    #[doc(alias = "setDefaultMidiOutputDevice")]
    pub fn set_default_midi_output_device(
        &mut self,
        _mt: &MessageThread<'_>,
        id: Option<&DeviceId>,
    ) -> Result<(), DeviceError> {
        self.shared.edit(|state| {
            let midi = &mut state.midi;
            if midi.default_output.as_ref() != id {
                midi.default_output = id.cloned();
                midi.output = None;
                state.changes.send(());
            }
            midi.open_output()
        })
    }

    /// The selected MIDI output, whether or not it is open.
    /// ```
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// assert_eq!(manager.default_midi_output_id(mt), None);
    /// # });
    /// ```
    #[doc(alias = "getDefaultMidiOutputIdentifier")]
    #[must_use]
    pub fn default_midi_output_id(&self, _mt: &MessageThread<'_>) -> Option<DeviceId> {
        self.shared.state.borrow().midi.default_output.clone()
    }

    /// The selected MIDI output, for sending to it, or `None` if none is selected or it is not
    /// open. The manager cannot be used otherwise while the returned guard is held.
    /// ```
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// use syrp_midi::MidiMessage;
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// if let Some(mut output) = manager.default_midi_output(mt) {
    ///     output.send(&MidiMessage::note_on(1, 60, 100).unwrap()).unwrap();
    /// }
    /// # });
    /// ```
    #[doc(alias = "getDefaultMidiOutput")]
    #[must_use]
    pub fn default_midi_output(
        &mut self,
        _mt: &MessageThread<'_>,
    ) -> Option<RefMut<'_, dyn MidiOutput + 'static>> {
        RefMut::filter_map(self.shared.state.borrow_mut(), |state| {
            state.midi.output.as_mut().map(|open| &mut *open.port)
        })
        .ok()
    }
}
