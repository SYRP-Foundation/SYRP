// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The device type and device, written against the endpoint seam.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use syrp_device_api::{
    AudioCallback, AudioDevice, AudioDeviceSetup, AudioDeviceType, ChannelMask,
    DeviceChangeNotifier, DeviceError, DeviceId, DeviceInfo,
};

use crate::caps::Capabilities;
use crate::endpoint::{Backend, Endpoint, Flow};
use crate::{WasapiError, WasapiErrorKind, WasapiMode};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The device type of one mode over a [`Backend`].
pub(crate) struct DeviceType<B> {
    backend: Arc<B>,
    mode: WasapiMode,
    notifier: Mutex<Option<DeviceChangeNotifier>>,
}

impl<B: Backend> DeviceType<B> {
    pub(crate) fn new(backend: B, mode: WasapiMode) -> Self {
        DeviceType {
            backend: Arc::new(backend),
            mode,
            notifier: Mutex::new(None),
        }
    }

    pub(crate) fn mode(&self) -> WasapiMode {
        self.mode
    }

    /// Render endpoints, then capture endpoints.
    pub(crate) fn try_devices(&self) -> Result<Vec<DeviceInfo>, WasapiError> {
        self.backend.run(|b| {
            let mut all = b.list(Flow::Render)?;
            all.extend(b.list(Flow::Capture)?);
            Ok(all)
        })
    }

    pub(crate) fn try_default_device(&self) -> Result<Option<DeviceId>, WasapiError> {
        self.backend.run(B::default_render)
    }

    pub(crate) fn try_create(&self, id: &DeviceId) -> Result<Device<B>, WasapiError> {
        let mode = self.mode;
        let (info, caps) = self.backend.run(|b| {
            let endpoint = b.endpoint(id)?;
            Ok((endpoint.info()?, Capabilities::query(&endpoint, mode)?))
        })?;
        Ok(Device {
            _backend: Arc::clone(&self.backend),
            info,
            caps,
        })
    }
}

impl<B: Backend> AudioDeviceType for DeviceType<B> {
    fn name(&self) -> &str {
        self.mode.type_name()
    }

    fn devices(&self) -> Vec<DeviceInfo> {
        self.try_devices().unwrap_or_default()
    }

    fn default_device(&self) -> Option<DeviceId> {
        self.try_default_device().unwrap_or_default()
    }

    fn create(&self, id: &DeviceId) -> Result<Box<dyn AudioDevice>, DeviceError> {
        Ok(Box::new(self.try_create(id)?))
    }

    fn set_change_notifier(&self, notifier: Option<DeviceChangeNotifier>) {
        *lock(&self.notifier) = notifier;
    }
}

/// One render or capture endpoint in one mode.
pub(crate) struct Device<B> {
    _backend: Arc<B>,
    info: DeviceInfo,
    caps: Capabilities,
}

impl<B: Backend> Device<B> {
    fn channels(&self, flow: Flow) -> u32 {
        if self.caps.flow == flow {
            u32::from(self.caps.mix.channels).min(ChannelMask::MAX_CHANNELS)
        } else {
            0
        }
    }

    /// Whether `setup` asks only for what the endpoint offers.
    fn check(&self, setup: &AudioDeviceSetup) -> Result<(), WasapiError> {
        let rate_ok = self
            .caps
            .rates
            .iter()
            .any(|&r| f64::from(r) == setup.sample_rate());
        let ok = rate_ok
            && self.caps.sizes.contains(&setup.buffer_size())
            && setup.inputs().span() <= self.channels(Flow::Capture)
            && setup.outputs().span() <= self.channels(Flow::Render);
        if ok {
            Ok(())
        } else {
            let kind = WasapiErrorKind::Contract(DeviceError::UnsupportedSetup);
            Err(WasapiError::new(kind, "open"))
        }
    }

    pub(crate) fn try_open(&mut self, setup: &AudioDeviceSetup) -> Result<(), WasapiError> {
        self.check(setup)?;
        // Streams are B3, the next increment of WP-2.2-08.
        let kind = WasapiErrorKind::Contract(DeviceError::UnsupportedSetup);
        Err(WasapiError::new(
            kind,
            "open (streams are not implemented yet)",
        ))
    }
}

fn channel_names(prefix: &str, count: u32) -> Vec<String> {
    (1..=count).map(|c| format!("{prefix} {c}")).collect()
}

impl<B: Backend> AudioDevice for Device<B> {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn input_channel_names(&self) -> Vec<String> {
        channel_names("Input", self.channels(Flow::Capture))
    }

    fn output_channel_names(&self) -> Vec<String> {
        channel_names("Output", self.channels(Flow::Render))
    }

    fn available_sample_rates(&self) -> Vec<f64> {
        self.caps.rates.iter().map(|&r| f64::from(r)).collect()
    }

    fn available_buffer_sizes(&self) -> Vec<u32> {
        self.caps.sizes.clone()
    }

    fn open(&mut self, setup: &AudioDeviceSetup) -> Result<(), DeviceError> {
        Ok(self.try_open(setup)?)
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
        Some(0)
    }
}
