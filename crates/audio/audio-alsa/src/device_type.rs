// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The device type over any [`Backend`]: listing, creating devices, and watching for changes.

use std::sync::{Arc, Mutex, PoisonError};

use syrp_device_api::{DeviceChangeNotifier, DeviceError, DeviceId, DeviceInfo};

use crate::device::Device;
use crate::pcm::{Backend, PcmSource, card_of};
use crate::watch::Watcher;
use crate::{AlsaError, list};

pub(crate) struct DeviceType<B: Backend> {
    backend: Arc<B>,
    watcher: Mutex<Option<Watcher>>,
}

impl<B: Backend> DeviceType<B> {
    pub fn new(backend: B) -> Self {
        DeviceType {
            backend: Arc::new(backend),
            watcher: Mutex::new(None),
        }
    }

    pub fn devices(&self) -> Result<Vec<DeviceInfo>, AlsaError> {
        list::devices(&*self.backend)
    }

    pub fn default_device(&self) -> Result<Option<DeviceId>, AlsaError> {
        list::default_device(&*self.backend)
    }

    fn find(&self, id: &DeviceId) -> Result<DeviceInfo, AlsaError> {
        let found = self.devices()?.into_iter().find(|d| d.id() == id);
        found.ok_or(DeviceError::NotFound.into())
    }

    pub fn create(&self, id: &DeviceId) -> Result<Device<B>, AlsaError> {
        let info = self.find(id)?;
        let source = Some(PcmSource::Name(id.as_str().to_owned()));
        let backend = Arc::clone(&self.backend);
        Ok(Device::new(backend, info, source.clone(), source, true))
    }

    /// One device from the input of `input` and the output of `output`.
    pub fn create_duplex(
        &self,
        input: &DeviceId,
        output: &DeviceId,
    ) -> Result<Device<B>, AlsaError> {
        if input == output {
            return self.create(input);
        }
        let (from, to) = (self.find(input)?, self.find(output)?);
        let info = DeviceInfo::new(
            DeviceId::new(format!("{input}+{output}")),
            format!("{} + {}", from.name(), to.name()),
        );
        let source = |id: &DeviceId| Some(PcmSource::Name(id.as_str().to_owned()));
        let same_card = card_of(input).is_some() && card_of(input) == card_of(output);
        let backend = Arc::clone(&self.backend);
        let (capture, playback) = (source(input), source(output));
        Ok(Device::new(backend, info, capture, playback, same_card))
    }

    /// Replaces the notifier; the old one hears nothing more once this returns.
    pub fn set_change_notifier(
        &self,
        notifier: Option<DeviceChangeNotifier>,
    ) -> Result<(), AlsaError> {
        let mut slot = self.watcher.lock().unwrap_or_else(PoisonError::into_inner);
        *slot = None;
        if let Some(notifier) = notifier {
            *slot = Some(Watcher::start(Arc::clone(&self.backend), notifier)?);
        }
        Ok(())
    }
}
