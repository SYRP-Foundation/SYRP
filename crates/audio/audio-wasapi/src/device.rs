// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The device type and device, written against the endpoint seam.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use syrp_device_api::{
    AudioCallback, AudioDevice, AudioDeviceSetup, AudioDeviceType, ChannelMask,
    DeviceChangeNotifier, DeviceError, DeviceId, DeviceInfo,
};

use crate::caps::{Capabilities, Offer};
use crate::endpoint::{Backend, Endpoint, Flow, Streaming};
use crate::format::WireFormat;
use crate::session::{Plan, Session};
use crate::watch::Watcher;
use crate::{WasapiError, WasapiErrorKind, WasapiMode};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The device type of one mode over a [`Backend`].
pub(crate) struct DeviceType<B> {
    backend: Arc<B>,
    mode: WasapiMode,
    watcher: Mutex<Option<Watcher>>,
}

impl<B: Backend> DeviceType<B> {
    pub(crate) fn new(backend: B, mode: WasapiMode) -> Self {
        DeviceType {
            backend: Arc::new(backend),
            mode,
            watcher: Mutex::new(None),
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
        let (info, caps) = self.read(id)?;
        let side = Some(Side {
            id: id.clone(),
            mix: caps.mix,
        });
        let (input, output) = match caps.flow {
            Flow::Capture => (side, None),
            Flow::Render => (None, side),
        };
        Ok(self.device(info, input, output, caps.offer))
    }

    pub(crate) fn try_create_duplex(
        &self,
        input: &DeviceId,
        output: &DeviceId,
    ) -> Result<Device<B>, WasapiError> {
        let side = |id: &DeviceId, flow| {
            let (info, caps) = self.read(id)?;
            if caps.flow != flow {
                let kind = WasapiErrorKind::Contract(DeviceError::NotFound);
                return Err(WasapiError::new(kind, "create_duplex"));
            }
            let side = Side {
                id: id.clone(),
                mix: caps.mix,
            };
            Ok((info, side, caps.offer))
        };
        let (in_info, in_side, in_offer) = side(input, Flow::Capture)?;
        let (out_info, out_side, out_offer) = side(output, Flow::Render)?;
        let info = DeviceInfo::new(
            DeviceId::new(format!("{output}+{input}")),
            format!("{} + {}", out_info.name(), in_info.name()),
        );
        let offer = in_offer.common(&out_offer, self.mode);
        Ok(self.device(info, Some(in_side), Some(out_side), offer))
    }

    pub(crate) fn try_set_change_notifier(
        &self,
        notifier: Option<DeviceChangeNotifier>,
    ) -> Result<(), WasapiError> {
        // The old watcher ends first, and outside the lock, because ending one waits for it.
        let old = lock(&self.watcher).take();
        drop(old);
        if let Some(notifier) = notifier {
            let watcher = Watcher::start(Arc::clone(&self.backend), notifier)?;
            let raced = lock(&self.watcher).replace(watcher);
            drop(raced);
        }
        Ok(())
    }

    fn read(&self, id: &DeviceId) -> Result<(DeviceInfo, Capabilities), WasapiError> {
        let mode = self.mode;
        self.backend.run(|b| {
            let endpoint = b.endpoint(id)?;
            Ok((endpoint.info()?, Capabilities::query(&endpoint, mode)?))
        })
    }

    fn device(
        &self,
        info: DeviceInfo,
        input: Option<Side>,
        output: Option<Side>,
        offer: Offer,
    ) -> Device<B> {
        Device {
            backend: Arc::clone(&self.backend),
            mode: self.mode,
            info,
            input,
            output,
            offer,
            session: None,
            lost: false,
        }
    }
}

impl<B: Backend<Endpoint: Streaming>> AudioDeviceType for DeviceType<B> {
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
        // The trait cannot report a failure; without a watcher the notifier hears nothing.
        let _ = self.try_set_change_notifier(notifier);
    }
}

/// One endpoint of a device, as it was when the device was created.
#[derive(Debug, Clone)]
pub(crate) struct Side {
    pub(crate) id: DeviceId,
    pub(crate) mix: WireFormat,
}

/// One render or capture endpoint in one mode, or one of each.
pub(crate) struct Device<B> {
    backend: Arc<B>,
    mode: WasapiMode,
    info: DeviceInfo,
    input: Option<Side>,
    output: Option<Side>,
    offer: Offer,
    session: Option<Session>,
    /// A session was lost. The device stays unusable, because what it offers may have changed.
    lost: bool,
}

impl<B: Backend<Endpoint: Streaming>> Device<B> {
    fn side(&self, flow: Flow) -> Option<&Side> {
        match flow {
            Flow::Capture => self.input.as_ref(),
            Flow::Render => self.output.as_ref(),
        }
    }

    fn channels(&self, flow: Flow) -> u32 {
        let channels = self.side(flow).map_or(0, |s| u32::from(s.mix.channels));
        channels.min(ChannelMask::MAX_CHANNELS)
    }

    /// Whether `setup` asks only for what the endpoint offers.
    fn check(&self, setup: &AudioDeviceSetup) -> Result<(), WasapiError> {
        let rate_ok = self
            .offer
            .rates
            .iter()
            .any(|&r| f64::from(r) == setup.sample_rate());
        let ok = rate_ok
            && self.offer.sizes.contains(&setup.buffer_size())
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
        self.close();
        if self.lost {
            return Err(WasapiError::new(WasapiErrorKind::Invalidated, "open"));
        }
        if self.offer.rates.is_empty() {
            self.reread_exclusive()?;
        }
        self.check(setup)?;
        let plan = Plan {
            mode: self.mode,
            input: self.input.clone(),
            output: self.output.clone(),
            setup: *setup,
        };
        let session = Session::open(Arc::clone(&self.backend), plan).map_err(gone)?;
        self.session = Some(session);
        Ok(())
    }

    /// Exclusive mode was unavailable when the device was created. Tries again, and reports
    /// why if it still is.
    fn reread_exclusive(&mut self) -> Result<(), WasapiError> {
        let (input, output, mode) = (&self.input, &self.output, self.mode);
        let offer = self.backend.run(|b| {
            let mut offers = Vec::new();
            for side in input.iter().chain(output) {
                let endpoint = b.endpoint(&side.id)?;
                let caps = Capabilities::query(&endpoint, mode)?;
                if caps.offer.rates.is_empty() {
                    endpoint.accepts_exclusive(&caps.mix)?;
                }
                offers.push(caps.offer);
            }
            Ok(offers.into_iter().reduce(|a, b| a.common(&b, mode)))
        });
        self.offer = offer.map_err(gone)?.unwrap_or_default();
        Ok(())
    }

    pub(crate) fn try_start(
        &mut self,
        callback: Box<dyn AudioCallback>,
    ) -> Result<(), WasapiError> {
        if self.lost {
            return Err(WasapiError::new(WasapiErrorKind::Invalidated, "start"));
        }
        let kind = WasapiErrorKind::Contract(DeviceError::NotOpen);
        let session = self.session.as_mut();
        session
            .ok_or(WasapiError::new(kind, "start"))?
            .start(callback)
    }
}

/// An endpoint that was there when the device was created and is not now was disconnected.
fn gone(e: WasapiError) -> WasapiError {
    match e.kind() {
        WasapiErrorKind::Contract(DeviceError::NotFound) => {
            WasapiError::new(WasapiErrorKind::Invalidated, e.operation())
        }
        _ => e,
    }
}

fn channel_names(prefix: &str, count: u32) -> Vec<String> {
    (1..=count).map(|c| format!("{prefix} {c}")).collect()
}

impl<B: Backend<Endpoint: Streaming>> AudioDevice for Device<B> {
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
        self.offer.rates.iter().map(|&r| f64::from(r)).collect()
    }

    fn available_buffer_sizes(&self) -> Vec<u32> {
        self.offer.sizes.clone()
    }

    fn open(&mut self, setup: &AudioDeviceSetup) -> Result<(), DeviceError> {
        Ok(self.try_open(setup)?)
    }

    fn close(&mut self) {
        if let Some(session) = self.session.take() {
            self.lost |= session.is_lost();
        }
    }

    fn current_setup(&self) -> Option<AudioDeviceSetup> {
        self.session.as_ref().map(Session::setup)
    }

    fn start(&mut self, callback: Box<dyn AudioCallback>) -> Result<(), DeviceError> {
        Ok(self.try_start(callback)?)
    }

    fn stop(&mut self) -> Option<Box<dyn AudioCallback>> {
        self.session.as_mut()?.stop()
    }

    fn is_running(&self) -> bool {
        self.session.as_ref().is_some_and(Session::is_running)
    }

    fn input_latency(&self) -> u32 {
        self.session
            .as_ref()
            .map_or(0, |s| s.latency(Flow::Capture))
    }

    fn output_latency(&self) -> u32 {
        self.session.as_ref().map_or(0, |s| s.latency(Flow::Render))
    }

    fn xrun_count(&self) -> Option<u64> {
        Some(self.session.as_ref().map_or(0, Session::xruns))
    }
}
