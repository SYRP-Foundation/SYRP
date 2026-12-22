//! One CoreAudio device behind the `AudioDevice` trait.

use std::fmt;
use std::sync::Arc;

use syrp_device_api::{AudioCallback, AudioDevice, AudioDeviceSetup, DeviceError, DeviceInfo};

use crate::hal::Hal;

/// One CoreAudio device, made by [`CoreAudioDeviceType`](crate::CoreAudioDeviceType).
///
/// Only [`info`](AudioDevice::info) works so far: its channel names, rates, sizes and latency
/// are still empty or 0, and it cannot be opened.
/// ```
/// use syrp_device_api::{AudioDevice, AudioDeviceType};
/// if let Ok(ty) = syrp_audio_coreaudio::CoreAudioDeviceType::new()
///     && let Some(id) = ty.default_device()
/// {
///     let device = ty.try_create(&id)?;
///     assert_eq!(device.info().id(), &id);
/// }
/// # Ok::<(), syrp_audio_coreaudio::CoreAudioError>(())
/// ```
pub struct CoreAudioDevice {
    _hal: Arc<dyn Hal>,
    info: DeviceInfo,
}

impl CoreAudioDevice {
    pub(crate) fn new(hal: Arc<dyn Hal>, info: DeviceInfo) -> Self {
        CoreAudioDevice { _hal: hal, info }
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
        Vec::new()
    }

    fn output_channel_names(&self) -> Vec<String> {
        Vec::new()
    }

    fn available_sample_rates(&self) -> Vec<f64> {
        Vec::new()
    }

    fn available_buffer_sizes(&self) -> Vec<u32> {
        Vec::new()
    }

    /// Always [`DeviceError::UnsupportedSetup`] until opening lands (B3).
    fn open(&mut self, _setup: &AudioDeviceSetup) -> Result<(), DeviceError> {
        Err(DeviceError::UnsupportedSetup)
    }

    fn close(&mut self) {}

    fn current_setup(&self) -> Option<AudioDeviceSetup> {
        None
    }

    fn start(&mut self, _callback: Box<dyn AudioCallback>) -> Result<(), DeviceError> {
        Err(DeviceError::NotOpen)
    }

    fn stop(&mut self) -> Option<Box<dyn AudioCallback>> {
        None
    }

    fn is_running(&self) -> bool {
        false
    }

    fn input_latency(&self) -> u32 {
        0
    }

    fn output_latency(&self) -> u32 {
        0
    }

    fn xrun_count(&self) -> Option<u64> {
        None
    }
}
