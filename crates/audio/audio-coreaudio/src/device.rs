//! One CoreAudio device behind the `AudioDevice` trait.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use syrp_device_api::{AudioCallback, AudioDevice, AudioDeviceSetup, DeviceError, DeviceInfo};

use crate::hal::{Direction, Hal, HalResult, ObjectId};
use crate::{CoreAudioError, caps, negotiate};

/// One CoreAudio device, made by [`CoreAudioDeviceType`](crate::CoreAudioDeviceType).
///
/// Its channels, rates, sizes and latency are read from the HAL on every call, so they follow
/// changes made in Audio MIDI Setup. They are empty or 0 once the device has gone.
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
    setup: Option<AudioDeviceSetup>,
}

impl CoreAudioDevice {
    pub(crate) fn new(hal: Arc<dyn Hal>, info: DeviceInfo) -> Self {
        CoreAudioDevice {
            hal,
            info,
            confirm_timeout: negotiate::CONFIRM_TIMEOUT,
            setup: None,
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
        self.setup = Some(*setup);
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
        self.setup = None;
    }

    fn current_setup(&self) -> Option<AudioDeviceSetup> {
        self.setup
    }

    /// Always fails until running lands: [`DeviceError::NotOpen`] when closed, otherwise
    /// [`DeviceError::UnsupportedSetup`].
    fn start(&mut self, _callback: Box<dyn AudioCallback>) -> Result<(), DeviceError> {
        match self.setup {
            None => Err(DeviceError::NotOpen),
            Some(_) => Err(DeviceError::UnsupportedSetup),
        }
    }

    fn stop(&mut self) -> Option<Box<dyn AudioCallback>> {
        None
    }

    fn is_running(&self) -> bool {
        false
    }

    fn input_latency(&self) -> u32 {
        self.latency(Direction::Input)
    }

    fn output_latency(&self) -> u32 {
        self.latency(Direction::Output)
    }

    fn xrun_count(&self) -> Option<u64> {
        None
    }
}
