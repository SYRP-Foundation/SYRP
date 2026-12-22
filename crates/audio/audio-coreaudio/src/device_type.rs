//! The backend entry point: enumeration, the default device and device creation.

use std::fmt;
use std::sync::Arc;

use syrp_device_api::{
    AudioDevice, AudioDeviceType, DeviceChangeNotifier, DeviceError, DeviceId, DeviceInfo,
};

use crate::caps;
use crate::hal::{Direction, Hal, ObjectId};
use crate::{CoreAudioDevice, CoreAudioError};

/// The macOS audio backend: lists CoreAudio devices and creates [`CoreAudioDevice`]s.
///
/// A device's [`DeviceId`] is its CoreAudio UID, which survives unplugging and reboots.
/// ```
/// use syrp_audio_coreaudio::{CoreAudioDeviceType, CoreAudioError};
/// use syrp_device_api::AudioDeviceType;
/// match CoreAudioDeviceType::new() {
///     Ok(ty) => assert_eq!(ty.name(), "CoreAudio"),
///     Err(e) => assert_eq!(e, CoreAudioError::Unavailable), // not macOS
/// }
/// ```
pub struct CoreAudioDeviceType {
    hal: Arc<dyn Hal>,
}

impl CoreAudioDeviceType {
    /// Connects to the system's CoreAudio HAL.
    ///
    /// # Errors
    /// [`CoreAudioError::Unavailable`] on every OS except macOS.
    /// ```
    /// let ty = syrp_audio_coreaudio::CoreAudioDeviceType::new();
    /// assert_eq!(ty.is_ok(), cfg!(target_os = "macos"));
    /// ```
    #[doc(alias = "createAudioIODeviceType_CoreAudio")]
    pub fn new() -> Result<Self, CoreAudioError> {
        #[cfg(target_os = "macos")]
        return Ok(Self::with_hal(Arc::new(crate::mac::MacHal)));
        #[cfg(not(target_os = "macos"))]
        Err(CoreAudioError::Unavailable)
    }

    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn with_hal(hal: Arc<dyn Hal>) -> Self {
        CoreAudioDeviceType { hal }
    }

    /// [`devices`](AudioDeviceType::devices), keeping the reason when the list cannot be read.
    ///
    /// A device that disappears while the list is being built is left out.
    ///
    /// # Errors
    /// [`CoreAudioError::Status`] if the HAL refuses the device list.
    /// ```
    /// if let Ok(ty) = syrp_audio_coreaudio::CoreAudioDeviceType::new() {
    ///     for info in ty.try_devices()? {
    ///         println!("{} ({})", info.name(), info.id());
    ///     }
    /// }
    /// # Ok::<(), syrp_audio_coreaudio::CoreAudioError>(())
    /// ```
    pub fn try_devices(&self) -> Result<Vec<DeviceInfo>, CoreAudioError> {
        let ids = self.hal.devices()?;
        Ok(ids.into_iter().filter_map(|id| self.describe(id)).collect())
    }

    /// [`default_device`](AudioDeviceType::default_device), keeping the reason when it cannot
    /// be read.
    ///
    /// # Errors
    /// [`CoreAudioError::Status`] if a HAL call fails.
    /// ```
    /// if let Ok(ty) = syrp_audio_coreaudio::CoreAudioDeviceType::new() {
    ///     let _default_output = ty.try_default_device()?;
    /// }
    /// # Ok::<(), syrp_audio_coreaudio::CoreAudioError>(())
    /// ```
    pub fn try_default_device(&self) -> Result<Option<DeviceId>, CoreAudioError> {
        let Some(id) = self.hal.default_output()? else {
            return Ok(None);
        };
        Ok(Some(DeviceId::new(self.hal.uid(id)?)))
    }

    /// [`create`](AudioDeviceType::create), returning the concrete device and the full error.
    ///
    /// # Errors
    /// [`DeviceError::NotFound`] (as [`CoreAudioError::Device`]) if no listed device has `id`,
    /// or [`CoreAudioError::Status`] if a HAL call fails.
    /// ```
    /// use syrp_device_api::{DeviceError, DeviceId};
    /// if let Ok(ty) = syrp_audio_coreaudio::CoreAudioDeviceType::new() {
    ///     let missing = ty.try_create(&DeviceId::new("no such uid"));
    ///     assert_eq!(missing.err(), Some(DeviceError::NotFound.into()));
    /// }
    /// ```
    pub fn try_create(&self, id: &DeviceId) -> Result<CoreAudioDevice, CoreAudioError> {
        let device = self.hal.find(id.as_str())?;
        let info = device
            .and_then(|d| self.describe(d))
            .ok_or(DeviceError::NotFound)?;
        Ok(CoreAudioDevice::new(Arc::clone(&self.hal), info))
    }

    /// The id and name of a device with at least one channel; `None` for any other object.
    fn describe(&self, device: ObjectId) -> Option<DeviceInfo> {
        let count = |side| caps::channel_count(&*self.hal, device, side).unwrap_or(0);
        if count(Direction::Input) == 0 && count(Direction::Output) == 0 {
            return None;
        }
        let uid = self.hal.uid(device).ok()?;
        let name = self.hal.name(device).ok().filter(|n| !n.is_empty());
        let name = name.unwrap_or_else(|| uid.clone());
        Some(DeviceInfo::new(DeviceId::new(uid), name))
    }
}

impl fmt::Debug for CoreAudioDeviceType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CoreAudioDeviceType")
            .finish_non_exhaustive()
    }
}

impl AudioDeviceType for CoreAudioDeviceType {
    fn name(&self) -> &str {
        "CoreAudio"
    }

    fn devices(&self) -> Vec<DeviceInfo> {
        self.try_devices().unwrap_or_default()
    }

    fn default_device(&self) -> Option<DeviceId> {
        self.try_default_device().ok().flatten()
    }

    fn create(&self, id: &DeviceId) -> Result<Box<dyn AudioDevice>, DeviceError> {
        Ok(Box::new(self.try_create(id)?))
    }

    /// Accepted and ignored until change notifications land (B4).
    fn set_change_notifier(&self, _notifier: Option<DeviceChangeNotifier>) {}
}
