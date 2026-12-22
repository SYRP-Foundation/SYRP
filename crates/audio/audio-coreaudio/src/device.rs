//! One CoreAudio device behind the `AudioDevice` trait.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use syrp_device_api::{AudioCallback, AudioDevice, AudioDeviceSetup, DeviceError, DeviceInfo};

use crate::hal::{Direction, Event, Hal, HalResult, Listener, ObjectId, Subscription};
use crate::io::{IoBuffers, IoGate};
use crate::session::{Run, Session};
use crate::xruns::Xruns;
use crate::{CoreAudioError, caps, negotiate};

/// One CoreAudio device, made by [`CoreAudioDeviceType`](crate::CoreAudioDeviceType).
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
    /// How long the device may take to confirm each setting.
    pub(crate) confirm_timeout: Duration,
    open: Option<Open>,
}

/// What `open` set up.
struct Open {
    object: ObjectId,
    setup: AudioDeviceSetup,
    /// `None` if the HAL does not report overloads for this device.
    xruns: Option<Xruns>,
    session: Arc<Session>,
    /// Ends the session when the device goes away or changes its rate.
    _watching: [Subscription; 2],
}

impl Open {
    fn new(
        hal: &Arc<dyn Hal>,
        object: ObjectId,
        setup: AudioDeviceSetup,
    ) -> Result<Self, CoreAudioError> {
        let session = Arc::<Session>::default();
        let (watched, hal_then) = (Arc::downgrade(&session), Arc::clone(hal));
        // Looks at the device instead of trusting the event, so that a late notification about
        // the change `open` made itself does nothing.
        let check: Listener = Arc::new(move || {
            let fits = hal_then.is_alive(object) == Ok(true)
                && hal_then.nominal_rate(object) == Ok(setup.sample_rate());
            if let (false, Some(session)) = (fits, watched.upgrade()) {
                session.lose();
            }
        });
        let listen = |event| hal.listen(object, event, Arc::clone(&check));
        let watching = [listen(Event::Alive)?, listen(Event::NominalRate)?];
        // The device may have changed before the listeners were in place.
        check();
        if session.is_lost() {
            return Err(DeviceError::Disconnected.into());
        }
        Ok(Open {
            object,
            setup,
            xruns: Xruns::watch(&**hal, object).ok(),
            session,
            _watching: watching,
        })
    }
}

impl CoreAudioDevice {
    pub(crate) fn new(hal: Arc<dyn Hal>, info: DeviceInfo) -> Self {
        CoreAudioDevice {
            hal,
            info,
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
        let object = self.hal.find(self.info.id().as_str())?;
        let object = object.ok_or(DeviceError::Disconnected)?;
        negotiate::apply(&*self.hal, object, setup, self.confirm_timeout)?;
        self.open = Some(Open::new(&self.hal, object, *setup)?);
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
        // A replugged device has a new object, which this setup was never applied to.
        if self.hal.find(self.info.id().as_str())? != Some(open.object) {
            return Err(DeviceError::Disconnected.into());
        }
        for (side, mask) in [
            (Direction::Input, open.setup.inputs()),
            (Direction::Output, open.setup.outputs()),
        ] {
            if mask.count() > 0 && !self.hal.is_float(open.object, side)? {
                return Err(CoreAudioError::NotFloat);
            }
        }
        let buffers = IoBuffers::new(&open.setup)?;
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

    /// Runs `read` on the device object that has this UID now, or gives the default.
    fn read<T: Default>(&self, read: impl FnOnce(&dyn Hal, ObjectId) -> HalResult<T>) -> T {
        let device = self.hal.find(self.info.id().as_str()).ok().flatten();
        device
            .and_then(|d| read(&*self.hal, d).ok())
            .unwrap_or_default()
    }

    fn latency(&self, side: Direction) -> u32 {
        self.read(|hal, d| caps::latency(hal, d, side, hal.buffer_size(d)?))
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
        self.read(|hal, d| caps::channel_names(hal, d, Direction::Input))
    }

    fn output_channel_names(&self) -> Vec<String> {
        self.read(|hal, d| caps::channel_names(hal, d, Direction::Output))
    }

    fn available_sample_rates(&self) -> Vec<f64> {
        self.read(|hal, d| Ok(caps::rates(&hal.rate_ranges(d)?)))
    }

    fn available_buffer_sizes(&self) -> Vec<u32> {
        self.read(|hal, d| Ok(caps::buffer_sizes(hal.buffer_size_range(d)?)))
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
