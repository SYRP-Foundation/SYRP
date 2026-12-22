//! The backend entry point: enumeration, the default device and device creation.

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use syrp_device_api::{
    AudioDevice, AudioDeviceType, DeviceChangeNotifier, DeviceError, DeviceId, DeviceInfo,
};

use crate::caps;
use crate::hal::{Direction, Hal, HalResult, ObjectId};
use crate::watch::Watch;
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
    watch: Mutex<Option<Watch>>,
}

/// Every device with at least one channel.
pub(crate) fn list(hal: &dyn Hal) -> HalResult<Vec<DeviceInfo>> {
    let ids = hal.devices()?;
    Ok(ids.into_iter().filter_map(|id| describe(hal, id)).collect())
}

/// The id of the system default output.
pub(crate) fn default_device(hal: &dyn Hal) -> HalResult<Option<DeviceId>> {
    let device = hal.default_output()?;
    device.map(|id| hal.uid(id).map(DeviceId::new)).transpose()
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
        CoreAudioDeviceType {
            hal,
            watch: Mutex::new(None),
        }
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
        Ok(list(&*self.hal)?)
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
        Ok(default_device(&*self.hal)?)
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
            .and_then(|d| describe(&*self.hal, d))
            .ok_or(DeviceError::NotFound)?;
        Ok(CoreAudioDevice::new(Arc::clone(&self.hal), info))
    }

    /// [`set_change_notifier`](AudioDeviceType::set_change_notifier), keeping the reason when it
    /// fails.
    ///
    /// Each time the system reports a change, the notifier gets the removed devices, then the
    /// added ones, then `DefaultChanged` if the default output is another device.
    ///
    /// # Errors
    /// [`CoreAudioError::Status`] if a HAL call fails; there is no notifier then.
    /// ```
    /// use syrp_device_api::DeviceChangeNotifier;
    /// use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let lp = ManualLoop::new();
    /// let print = DeviceChangeNotifier::new(lp.task_sender(), |_, change| println!("{change:?}"));
    /// if let Ok(ty) = syrp_audio_coreaudio::CoreAudioDeviceType::new() {
    ///     ty.try_set_change_notifier(Some(print))?;
    /// }
    /// # Ok::<(), syrp_audio_coreaudio::CoreAudioError>(())
    /// ```
    pub fn try_set_change_notifier(
        &self,
        notifier: Option<DeviceChangeNotifier>,
    ) -> Result<(), CoreAudioError> {
        let mut watch = self.watch.lock().unwrap_or_else(PoisonError::into_inner);
        *watch = None;
        if let Some(notifier) = notifier {
            *watch = Some(Watch::new(&self.hal, notifier)?);
        }
        Ok(())
    }
}

/// The id and name of a device with at least one channel; `None` for any other object.
fn describe(hal: &dyn Hal, device: ObjectId) -> Option<DeviceInfo> {
    let count = |side| caps::channel_count(hal, device, side).unwrap_or(0);
    if count(Direction::Input) == 0 && count(Direction::Output) == 0 {
        return None;
    }
    let uid = hal.uid(device).ok()?;
    let name = hal.name(device).ok().filter(|n| !n.is_empty());
    let name = name.unwrap_or_else(|| uid.clone());
    Some(DeviceInfo::new(DeviceId::new(uid), name))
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

    /// Does nothing but remove the old notifier if the HAL refuses the new one;
    /// [`try_set_change_notifier`](Self::try_set_change_notifier) tells.
    fn set_change_notifier(&self, notifier: Option<DeviceChangeNotifier>) {
        let _ = self.try_set_change_notifier(notifier);
    }
}
