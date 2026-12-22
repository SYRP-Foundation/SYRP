// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`AsioDeviceType`]: the installed drivers.

use std::fmt;
use std::sync::Arc;

use syrp_device_api::{
    AudioDevice, AudioDeviceType, DeviceChangeNotifier, DeviceError, DeviceId, DeviceInfo,
};
use syrp_loop_api::TaskSender;

use crate::catalog::SystemCatalog;
use crate::device::{AsioDevice, SharedNotifier};
use crate::driver::Catalog;
use crate::error::AsioError;
use crate::host::lock;

/// The ASIO drivers installed on this computer.
///
/// Listing works in every build. Creating a device needs the `asio-sdk` feature, which is not here yet; without it
/// [`create_device`](Self::create_device) fails with
/// [`AsioErrorKind::BuiltWithoutSdk`](crate::AsioErrorKind::BuiltWithoutSdk).
///
/// A [`DeviceId`] is the driver's class id, which stays the same across runs and computers.
/// ASIO has no default device, so [`default_device`](AudioDeviceType::default_device) is
/// always `None`.
/// ```
/// use syrp_audio_asio::AsioDeviceType;
/// use syrp_device_api::AudioDeviceType;
/// use syrp_loop_api::{ManualLoop, MessageLoop};
/// let ty = AsioDeviceType::new(ManualLoop::new().task_sender());
/// assert_eq!(ty.name(), "ASIO");
/// for driver in ty.devices() {
///     println!("{}: {}", driver.id(), driver.name());
/// }
/// ```
#[doc(alias = "AudioIODeviceType")]
#[doc(alias = "createAudioIODeviceType_ASIO")]
pub struct AsioDeviceType {
    catalog: Arc<dyn Catalog>,
    sender: TaskSender,
    notifier: SharedNotifier,
}

impl AsioDeviceType {
    /// The installed drivers. `sender` posts to the message loop on which devices stop when
    /// their driver asks for a reset.
    /// ```
    /// use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let _ty = syrp_audio_asio::AsioDeviceType::new(ManualLoop::new().task_sender());
    /// ```
    #[must_use]
    pub fn new(sender: TaskSender) -> Self {
        Self::with_catalog(Arc::new(SystemCatalog), sender)
    }

    pub(crate) fn with_catalog(catalog: Arc<dyn Catalog>, sender: TaskSender) -> Self {
        AsioDeviceType {
            catalog,
            sender,
            notifier: SharedNotifier::default(),
        }
    }

    /// [`AudioDeviceType::create`] with the concrete device and the ASIO error.
    ///
    /// This loads the driver to read what it offers, then unloads it again.
    ///
    /// # Errors
    /// [`DeviceError::NotFound`] if no installed driver has `id`, or what loading the driver
    /// failed with.
    /// ```
    /// use syrp_audio_asio::AsioDeviceType;
    /// use syrp_device_api::{DeviceError, DeviceId};
    /// use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let ty = AsioDeviceType::new(ManualLoop::new().task_sender());
    /// let e = ty.create_device(&DeviceId::new("no such driver")).unwrap_err();
    /// assert_eq!(DeviceError::from(e), DeviceError::NotFound);
    /// ```
    pub fn create_device(&self, id: &DeviceId) -> Result<AsioDevice, AsioError> {
        let info = (self.catalog.drivers().into_iter())
            .find(|driver| driver.id() == id)
            .ok_or(AsioError::contract(DeviceError::NotFound, "find driver"))?;
        AsioDevice::probe(
            info,
            Arc::clone(&self.catalog),
            self.sender.clone(),
            Arc::clone(&self.notifier),
        )
    }
}

impl AudioDeviceType for AsioDeviceType {
    fn name(&self) -> &str {
        "ASIO"
    }

    fn devices(&self) -> Vec<DeviceInfo> {
        self.catalog.drivers()
    }

    fn default_device(&self) -> Option<DeviceId> {
        None
    }

    fn create(&self, id: &DeviceId) -> Result<Box<dyn AudioDevice>, DeviceError> {
        Ok(Box::new(self.create_device(id)?))
    }

    fn set_change_notifier(&self, notifier: Option<DeviceChangeNotifier>) {
        *lock(&self.notifier) = notifier;
    }
}

impl fmt::Debug for AsioDeviceType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AsioDeviceType").finish_non_exhaustive()
    }
}
