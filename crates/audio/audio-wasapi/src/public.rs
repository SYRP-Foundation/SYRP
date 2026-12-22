// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The public Windows types: the device logic over the COM backend.

use std::fmt;

use syrp_device_api::{
    AudioCallback, AudioDevice, AudioDeviceSetup, AudioDeviceType, DeviceChangeNotifier,
    DeviceError, DeviceId, DeviceInfo,
};

use crate::com::ComBackend;
use crate::device::{Device, DeviceType};
use crate::{WasapiError, WasapiMode};

/// The WASAPI endpoints of this computer, used in one [`WasapiMode`]. Windows only.
///
/// Each active render or capture endpoint is one device. Its [`DeviceId`] is the Windows
/// endpoint id string, which stays the same across restarts.
/// ```
/// use syrp_audio_wasapi::{WasapiDeviceType, WasapiMode};
/// use syrp_device_api::AudioDeviceType;
/// let ty = WasapiDeviceType::new(WasapiMode::Shared);
/// for device in ty.devices() {
///     println!("{}: {}", device.id(), device.name());
/// }
/// ```
#[doc(alias = "createAudioIODeviceType_WASAPI")]
pub struct WasapiDeviceType {
    inner: DeviceType<ComBackend>,
}

impl WasapiDeviceType {
    /// The device type for `mode`. Makes no Windows calls.
    /// ```
    /// use syrp_audio_wasapi::{WasapiDeviceType, WasapiMode};
    /// let _ty = WasapiDeviceType::new(WasapiMode::Exclusive);
    /// ```
    #[must_use]
    pub fn new(mode: WasapiMode) -> Self {
        WasapiDeviceType {
            inner: DeviceType::new(ComBackend, mode),
        }
    }

    /// The mode its devices run in.
    /// ```
    /// use syrp_audio_wasapi::{WasapiDeviceType, WasapiMode};
    /// assert_eq!(WasapiDeviceType::new(WasapiMode::Shared).mode(), WasapiMode::Shared);
    /// ```
    #[must_use]
    pub fn mode(&self) -> WasapiMode {
        self.inner.mode()
    }

    /// The active endpoints, render first. [`AudioDeviceType::devices`] returns an empty list
    /// where this returns an error.
    ///
    /// # Errors
    /// The Windows call that failed.
    /// ```
    /// # use syrp_audio_wasapi::{WasapiDeviceType, WasapiMode};
    /// match WasapiDeviceType::new(WasapiMode::Shared).try_devices() {
    ///     Ok(devices) => println!("{} devices", devices.len()),
    ///     Err(e) => println!("cannot list devices: {e}"),
    /// }
    /// ```
    pub fn try_devices(&self) -> Result<Vec<DeviceInfo>, WasapiError> {
        self.inner.try_devices()
    }

    /// The console default render endpoint, or `None` if no render endpoint is active.
    ///
    /// # Errors
    /// The Windows call that failed.
    /// ```
    /// # use syrp_audio_wasapi::{WasapiDeviceType, WasapiMode};
    /// if let Ok(Some(id)) = WasapiDeviceType::new(WasapiMode::Shared).try_default_device() {
    ///     println!("default: {id}");
    /// }
    /// ```
    pub fn try_default_device(&self) -> Result<Option<DeviceId>, WasapiError> {
        self.inner.try_default_device()
    }

    /// Creates a closed device and reads the rates and buffer sizes it offers.
    ///
    /// # Errors
    /// `SYRP-DEVICE-0001` if no active endpoint has `id`, otherwise the Windows call that
    /// failed.
    /// ```
    /// # use syrp_audio_wasapi::{WasapiDeviceType, WasapiMode};
    /// let ty = WasapiDeviceType::new(WasapiMode::Shared);
    /// assert!(ty.create_device(&syrp_device_api::DeviceId::new("nope")).is_err());
    /// ```
    pub fn create_device(&self, id: &DeviceId) -> Result<WasapiDevice, WasapiError> {
        let inner = self.inner.try_create(id)?;
        Ok(WasapiDevice { inner })
    }

    /// Creates a closed device that records from the capture endpoint `input` while it plays
    /// to the render endpoint `output`. The render endpoint paces the callback.
    ///
    /// The endpoints run on their own clocks, so the input goes through a buffer that adds
    /// at least one period of latency (counted in `input_latency`) and that now and then drops
    /// or repeats a single frame, at most one in 512. The device's id names both endpoints,
    /// but only this method accepts them: `create` does not know the combined id.
    ///
    /// # Errors
    /// `SYRP-DEVICE-0001` if `input` is not an active capture endpoint or `output` not an
    /// active render endpoint, otherwise the Windows call that failed.
    /// ```
    /// # use syrp_audio_wasapi::{WasapiDeviceType, WasapiMode};
    /// let ty = WasapiDeviceType::new(WasapiMode::Shared);
    /// let nowhere = syrp_device_api::DeviceId::new("nope");
    /// assert!(ty.create_duplex(&nowhere, &nowhere).is_err());
    /// ```
    pub fn create_duplex(
        &self,
        input: &DeviceId,
        output: &DeviceId,
    ) -> Result<WasapiDevice, WasapiError> {
        let inner = self.inner.try_create_duplex(input, output)?;
        Ok(WasapiDevice { inner })
    }

    /// Installs (or with `None` removes) the notifier told about endpoints that become active
    /// or stop being active, and about a new console default render endpoint.
    /// [`AudioDeviceType::set_change_notifier`] ignores the error this returns.
    ///
    /// # Errors
    /// The Windows call that failed. No notifier is installed then.
    /// ```
    /// use syrp_audio_wasapi::{WasapiDeviceType, WasapiMode};
    /// use syrp_device_api::DeviceChangeNotifier;
    /// use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let main_loop = ManualLoop::new();
    /// let print = DeviceChangeNotifier::new(main_loop.task_sender(), |_, c| println!("{c:?}"));
    /// let ty = WasapiDeviceType::new(WasapiMode::Shared);
    /// if let Err(e) = ty.try_set_change_notifier(Some(print)) {
    ///     println!("changes will go unnoticed: {e}");
    /// }
    /// ```
    pub fn try_set_change_notifier(
        &self,
        notifier: Option<DeviceChangeNotifier>,
    ) -> Result<(), WasapiError> {
        self.inner.try_set_change_notifier(notifier)
    }
}

impl fmt::Debug for WasapiDeviceType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WasapiDeviceType")
            .field("mode", &self.mode())
            .finish_non_exhaustive()
    }
}

impl AudioDeviceType for WasapiDeviceType {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn devices(&self) -> Vec<DeviceInfo> {
        self.inner.devices()
    }

    fn default_device(&self) -> Option<DeviceId> {
        self.inner.default_device()
    }

    fn create(&self, id: &DeviceId) -> Result<Box<dyn AudioDevice>, DeviceError> {
        self.inner.create(id)
    }

    fn set_change_notifier(&self, notifier: Option<DeviceChangeNotifier>) {
        self.inner.set_change_notifier(notifier);
    }
}

/// One WASAPI endpoint, made by [`WasapiDeviceType::create_device`], or a pair of them, made by
/// [`WasapiDeviceType::create_duplex`]. Windows only.
///
/// The rates and buffer sizes are read when the device is created. Create it again to see a
/// format the user has since changed in the Windows sound settings.
/// ```
/// use syrp_audio_wasapi::{WasapiDeviceType, WasapiMode};
/// use syrp_device_api::AudioDevice;
/// let ty = WasapiDeviceType::new(WasapiMode::Shared);
/// if let Ok(Some(id)) = ty.try_default_device() {
///     let device = ty.create_device(&id)?;
///     println!("{}: {:?} Hz", device.info().name(), device.available_sample_rates());
/// }
/// # Ok::<(), syrp_audio_wasapi::WasapiError>(())
/// ```
pub struct WasapiDevice {
    inner: Device<ComBackend>,
}

impl WasapiDevice {
    /// [`AudioDevice::open`] with the backend's own error.
    ///
    /// # Errors
    /// `SYRP-DEVICE-0002` for a setup the device does not offer, `SYRP-DEVICE-0204` if the
    /// endpoint is gone or was lost while running, otherwise the Windows call that failed.
    /// ```
    /// # use syrp_audio_wasapi::{WasapiDeviceType, WasapiMode};
    /// # use syrp_device_api::AudioDeviceSetup;
    /// let ty = WasapiDeviceType::new(WasapiMode::Shared);
    /// if let Ok(Some(id)) = ty.try_default_device() {
    ///     let mut device = ty.create_device(&id)?;
    ///     assert!(device.try_open(&AudioDeviceSetup::new(1.0, 64)).is_err());
    /// }
    /// # Ok::<(), syrp_audio_wasapi::WasapiError>(())
    /// ```
    pub fn try_open(&mut self, setup: &AudioDeviceSetup) -> Result<(), WasapiError> {
        self.inner.try_open(setup)
    }

    /// [`AudioDevice::start`] with the backend's own error.
    ///
    /// # Errors
    /// `SYRP-DEVICE-0003` to `0005` as the contract says, otherwise the Windows call that
    /// failed.
    /// ```
    /// # use syrp_audio_wasapi::{WasapiDeviceType, WasapiMode};
    /// # use syrp_audio_api::{AudioBlock, AudioBlockMut};
    /// # use syrp_device_api::DeviceRtCtx;
    /// let ty = WasapiDeviceType::new(WasapiMode::Shared);
    /// if let Ok(Some(id)) = ty.try_default_device() {
    ///     let mut device = ty.create_device(&id)?;
    ///     let silence = |_: AudioBlock<'_, f32>, _: AudioBlockMut<'_, f32>, _: &mut DeviceRtCtx<'_>| {};
    ///     assert!(device.try_start(Box::new(silence)).is_err()); // not open
    /// }
    /// # Ok::<(), syrp_audio_wasapi::WasapiError>(())
    /// ```
    pub fn try_start(&mut self, callback: Box<dyn AudioCallback>) -> Result<(), WasapiError> {
        self.inner.try_start(callback)
    }
}

impl fmt::Debug for WasapiDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WasapiDevice")
            .field("info", self.inner.info())
            .finish_non_exhaustive()
    }
}

impl AudioDevice for WasapiDevice {
    fn info(&self) -> &DeviceInfo {
        self.inner.info()
    }

    fn input_channel_names(&self) -> Vec<String> {
        self.inner.input_channel_names()
    }

    fn output_channel_names(&self) -> Vec<String> {
        self.inner.output_channel_names()
    }

    fn available_sample_rates(&self) -> Vec<f64> {
        self.inner.available_sample_rates()
    }

    fn available_buffer_sizes(&self) -> Vec<u32> {
        self.inner.available_buffer_sizes()
    }

    fn open(&mut self, setup: &AudioDeviceSetup) -> Result<(), DeviceError> {
        self.inner.open(setup)
    }

    fn close(&mut self) {
        self.inner.close();
    }

    fn current_setup(&self) -> Option<AudioDeviceSetup> {
        self.inner.current_setup()
    }

    fn start(&mut self, callback: Box<dyn AudioCallback>) -> Result<(), DeviceError> {
        self.inner.start(callback)
    }

    fn stop(&mut self) -> Option<Box<dyn AudioCallback>> {
        self.inner.stop()
    }

    fn is_running(&self) -> bool {
        self.inner.is_running()
    }

    fn input_latency(&self) -> u32 {
        self.inner.input_latency()
    }

    fn output_latency(&self) -> u32 {
        self.inner.output_latency()
    }

    fn xrun_count(&self) -> Option<u64> {
        self.inner.xrun_count()
    }
}
