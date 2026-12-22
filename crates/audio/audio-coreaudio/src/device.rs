//! One CoreAudio device behind the `AudioDevice` trait.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use syrp_device_api::{
    AudioCallback, AudioDevice, AudioDeviceSetup, DeviceError, DeviceId, DeviceInfo,
};

use crate::caps::Sides;
use crate::duplex::Duplex;
use crate::hal::{Direction, Event, Hal, HalResult, Listener, ObjectId, Subscription};
use crate::io::{IoBuffers, IoGate};
use crate::session::{Run, Session};
use crate::xruns::Xruns;
use crate::{CoreAudioError, caps, negotiate};

/// One CoreAudio device, or an input and an output device used as one, made by
/// [`CoreAudioDeviceType`](crate::CoreAudioDeviceType).
///
/// Its channels, rates, sizes and latency are read from the HAL on every call, so they follow
/// changes made in Audio MIDI Setup. They are empty or 0 once the device has gone.
///
/// A device that is unplugged, or whose nominal rate another app changes, while it is open is
/// lost: a running callback gets `stopped` on a thread of the backend's own and
/// [`is_running`](AudioDevice::is_running) turns false. [`start`](AudioDevice::start) then fails
/// with [`DeviceError::Disconnected`] until the device is opened again, and
/// [`stop`](AudioDevice::stop) returns the callback.
/// ```
/// use syrp_device_api::{AudioDevice, AudioDeviceType};
/// if let Ok(ty) = syrp_audio_coreaudio::CoreAudioDeviceType::new()
///     && let Some(id) = ty.default_device()
/// {
///     let device = ty.try_create(&id)?;
///     println!("{}: {:?}", device.info().name(), device.available_sample_rates());
/// }
/// # Ok::<(), syrp_audio_coreaudio::CoreAudioError>(())
/// ```
pub struct CoreAudioDevice {
    hal: Arc<dyn Hal>,
    info: DeviceInfo,
    /// The UIDs behind the input and the output side, equal unless this is a duplex pair.
    uids: (DeviceId, DeviceId),
    /// How long the device may take to confirm each setting.
    pub(crate) confirm_timeout: Duration,
    open: Option<Open>,
}

/// What `open` set up.
struct Open {
    /// The device that runs: the aggregate for a duplex pair.
    object: ObjectId,
    first_input: u32,
    setup: AudioDeviceSetup,
    /// `None` if the HAL does not report overloads for this device.
    xruns: Option<Xruns>,
    session: Arc<Session>,
    /// Ends the session when a device goes away or changes its rate.
    _watching: Vec<Subscription>,
    /// Last, so that the aggregate is destroyed after everything that uses it.
    _duplex: Option<Duplex>,
}

impl Open {
    fn new(
        hal: &Arc<dyn Hal>,
        sides: Sides,
        duplex: Option<Duplex>,
        setup: AudioDeviceSetup,
    ) -> Result<Self, CoreAudioError> {
        let mut devices = vec![sides.output];
        if let Some(duplex) = &duplex {
            devices.extend([sides.input, duplex.object]);
        }
        let object = duplex.as_ref().map_or(sides.output, |d| d.object);
        let first_input = duplex.as_ref().map_or(0, |d| d.first_input);
        let session = Arc::<Session>::default();
        let (watched, hal_then) = (Arc::downgrade(&session), Arc::clone(hal));
        let expected = devices.clone();
        // Looks at the devices instead of trusting the event, so that a late notification about
        // the change `open` made itself does nothing.
        let check: Listener = Arc::new(move || {
            let fits = expected.iter().all(|d| {
                hal_then.is_alive(*d) == Ok(true)
                    && hal_then.nominal_rate(*d) == Ok(setup.sample_rate())
            });
            if let (false, Some(session)) = (fits, watched.upgrade()) {
                session.lose();
            }
        });
        let mut watching = Vec::new();
        for device in devices {
            for event in [Event::Alive, Event::NominalRate] {
                watching.push(hal.listen(device, event, Arc::clone(&check))?);
            }
        }
        // The device may have changed before the listeners were in place.
        check();
        if session.is_lost() {
            return Err(DeviceError::Disconnected.into());
        }
        Ok(Open {
            object,
            first_input,
            setup,
            xruns: Xruns::watch(&**hal, object).ok(),
            session,
            _watching: watching,
            _duplex: duplex,
        })
    }
}

impl CoreAudioDevice {
    pub(crate) fn new(hal: Arc<dyn Hal>, info: DeviceInfo) -> Self {
        let uids = (info.id().clone(), info.id().clone());
        Self::with_uids(hal, info, uids)
    }

    /// Two different devices as one.
    pub(crate) fn pair(hal: Arc<dyn Hal>, input: &DeviceInfo, output: &DeviceInfo) -> Self {
        let id = DeviceId::new(format!("{} + {}", input.id(), output.id()));
        let info = DeviceInfo::new(id, format!("{} + {}", input.name(), output.name()));
        Self::with_uids(hal, info, (input.id().clone(), output.id().clone()))
    }

    fn with_uids(hal: Arc<dyn Hal>, info: DeviceInfo, uids: (DeviceId, DeviceId)) -> Self {
        CoreAudioDevice {
            hal,
            info,
            uids,
            confirm_timeout: negotiate::CONFIRM_TIMEOUT,
            open: None,
        }
    }

    /// [`open`](AudioDevice::open), keeping the full reason when it fails.
    ///
    /// Sets the device's nominal rate and buffer size and waits for the HAL to confirm each.
    /// The nominal rate belongs to the device, so other apps that use it hear the change.
    ///
    /// # Errors
    /// The device is closed after any error, and unchanged after the first three:
    /// - [`CoreAudioError::RateNotOffered`], [`CoreAudioError::BufferSizeNotOffered`] or
    ///   [`CoreAudioError::ChannelsMissing`] for a setup outside what the device lists.
    /// - [`CoreAudioError::NotConfirmed`] if the device does not take a setting in time.
    /// - [`DeviceError::Disconnected`] (as [`CoreAudioError::Device`]) if it has gone.
    /// - [`CoreAudioError::Status`] if a HAL call fails.
    /// ```
    /// use syrp_device_api::{AudioDevice, AudioDeviceSetup, AudioDeviceType};
    /// if let Ok(ty) = syrp_audio_coreaudio::CoreAudioDeviceType::new()
    ///     && let Some(id) = ty.default_device()
    /// {
    ///     let mut device = ty.try_create(&id)?;
    ///     let error = device.try_open(&AudioDeviceSetup::new(1.0, 64)).unwrap_err();
    ///     println!("{error}"); // the device does not offer a sample rate of 1 Hz
    ///     assert!(device.current_setup().is_none());
    /// }
    /// # Ok::<(), syrp_audio_coreaudio::CoreAudioError>(())
    /// ```
    pub fn try_open(&mut self, setup: &AudioDeviceSetup) -> Result<(), CoreAudioError> {
        self.close();
        let (hal, timeout) = (&*self.hal, self.confirm_timeout);
        let sides = self.sides()?.ok_or(DeviceError::Disconnected)?;
        negotiate::check(hal, sides, setup)?;
        negotiate::set_rate(hal, sides.output, setup.sample_rate(), timeout)?;
        let mut object = sides.output;
        let mut duplex = None;
        if sides.input != sides.output {
            negotiate::set_rate(hal, sides.input, setup.sample_rate(), timeout)?;
            let uids = (self.uids.0.as_str(), self.uids.1.as_str());
            let made = duplex.insert(Duplex::new(&self.hal, sides, uids, timeout)?);
            object = made.object;
            negotiate::set_rate(hal, object, setup.sample_rate(), timeout)?;
        }
        negotiate::set_buffer_size(hal, object, setup.buffer_size(), timeout)?;
        self.open = Some(Open::new(&self.hal, sides, duplex, *setup)?);
        Ok(())
    }

    /// [`start`](AudioDevice::start), keeping the full reason when it fails.
    ///
    /// The callback's sample position comes from the HAL's timestamps, so it jumps ahead over
    /// dropped blocks. A callback that panics gets no more blocks and the device plays silence
    /// until [`stop`](AudioDevice::stop), which still returns the callback.
    ///
    /// # Errors
    /// The callback is dropped after any error. It has seen `about_to_start` and `stopped` only
    /// if the HAL refused to start the device or the device was lost while it started.
    /// - [`DeviceError::NotOpen`], [`DeviceError::AlreadyRunning`] or
    ///   [`DeviceError::Disconnected`], as [`CoreAudioError::Device`].
    /// - [`CoreAudioError::NotFloat`] if a stream in use does not carry float samples.
    /// - [`CoreAudioError::OutOfMemory`] if the audio buffers cannot be allocated.
    /// - [`CoreAudioError::Status`] if a HAL call fails.
    /// ```
    /// use syrp_audio_api::{AudioBlock, AudioBlockMut};
    /// use syrp_device_api::{AudioDeviceType, DeviceError, DeviceRtCtx};
    /// if let Ok(ty) = syrp_audio_coreaudio::CoreAudioDeviceType::new()
    ///     && let Some(id) = ty.default_device()
    /// {
    ///     let silence = |_: AudioBlock<'_, f32>, _: AudioBlockMut<'_, f32>, _: &mut DeviceRtCtx<'_>| {};
    ///     let error = ty.try_create(&id)?.try_start(Box::new(silence)).unwrap_err();
    ///     assert_eq!(error, DeviceError::NotOpen.into());
    /// }
    /// # Ok::<(), syrp_audio_coreaudio::CoreAudioError>(())
    /// ```
    pub fn try_start(
        &mut self,
        mut callback: Box<dyn AudioCallback>,
    ) -> Result<(), CoreAudioError> {
        let open = self.open.as_ref().ok_or(DeviceError::NotOpen)?;
        if open.session.is_lost() {
            return Err(DeviceError::Disconnected.into());
        }
        if open.session.is_running() {
            return Err(DeviceError::AlreadyRunning.into());
        }
        for (side, mask) in [
            (Direction::Input, open.setup.inputs()),
            (Direction::Output, open.setup.outputs()),
        ] {
            if mask.count() > 0 && !self.hal.is_float(open.object, side)? {
                return Err(CoreAudioError::NotFloat);
            }
        }
        let buffers = IoBuffers::new(&open.setup, open.first_input)?;
        callback.about_to_start(&open.setup);
        let gate = Arc::new(IoGate::new(buffers, callback));
        let io = match self.hal.start_io(open.object, Arc::clone(&gate)) {
            Ok(io) => io,
            Err(e) => {
                if let Some(mut callback) = gate.close() {
                    callback.stopped();
                }
                return Err(e.into());
            }
        };
        if let Err(run) = open.session.begin(Run { io, gate }) {
            drop(run.end());
            return Err(DeviceError::Disconnected.into());
        }
        Ok(())
    }

    /// The device objects that have the UIDs now; `None` if either has gone.
    fn sides(&self) -> HalResult<Option<Sides>> {
        let (input, output) = &self.uids;
        let output = self.hal.find(output.as_str())?;
        let input = match self.uids.0 == self.uids.1 {
            true => output,
            false => self.hal.find(input.as_str())?,
        };
        Ok(input
            .zip(output)
            .map(|(input, output)| Sides { input, output }))
    }

    /// Runs `read` on the devices as they are now, or gives the default.
    fn read<T: Default>(&self, read: impl FnOnce(&dyn Hal, Sides) -> HalResult<T>) -> T {
        let sides = self.sides().ok().flatten();
        sides
            .and_then(|s| read(&*self.hal, s).ok())
            .unwrap_or_default()
    }

    /// Of the device that runs when open, so that an aggregate's own latency counts.
    fn latency(&self, side: Direction) -> u32 {
        self.read(|hal, sides| match &self.open {
            Some(open) => caps::latency(hal, open.object, side, open.setup.buffer_size()),
            None => caps::latency(hal, sides.of(side), side, sides.buffer_size(hal)?),
        })
    }
}

impl fmt::Debug for CoreAudioDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CoreAudioDevice")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

impl AudioDevice for CoreAudioDevice {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn input_channel_names(&self) -> Vec<String> {
        self.read(|hal, s| caps::channel_names(hal, s.input, Direction::Input))
    }

    fn output_channel_names(&self) -> Vec<String> {
        self.read(|hal, s| caps::channel_names(hal, s.output, Direction::Output))
    }

    fn available_sample_rates(&self) -> Vec<f64> {
        self.read(|hal, s| s.rates(hal))
    }

    fn available_buffer_sizes(&self) -> Vec<u32> {
        self.read(|hal, s| s.buffer_sizes(hal))
    }

    fn open(&mut self, setup: &AudioDeviceSetup) -> Result<(), DeviceError> {
        Ok(self.try_open(setup)?)
    }

    fn close(&mut self) {
        drop(self.stop());
        self.open = None;
    }

    fn current_setup(&self) -> Option<AudioDeviceSetup> {
        self.open.as_ref().map(|o| o.setup)
    }

    fn start(&mut self, callback: Box<dyn AudioCallback>) -> Result<(), DeviceError> {
        Ok(self.try_start(callback)?)
    }

    fn stop(&mut self) -> Option<Box<dyn AudioCallback>> {
        self.open.as_ref()?.session.stop()
    }

    fn is_running(&self) -> bool {
        self.open.as_ref().is_some_and(|o| o.session.is_running())
    }

    fn input_latency(&self) -> u32 {
        self.latency(Direction::Input)
    }

    fn output_latency(&self) -> u32 {
        self.latency(Direction::Output)
    }

    fn xrun_count(&self) -> Option<u64> {
        self.open.as_ref()?.xruns.as_ref().map(Xruns::count)
    }
}

impl Drop for CoreAudioDevice {
    fn drop(&mut self) {
        self.close();
    }
}
