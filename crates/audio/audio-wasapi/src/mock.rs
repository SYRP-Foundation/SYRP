// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! A scripted backend for tests on every OS.

use std::cell::Cell;

use syrp_device_api::{DeviceError, DeviceId, DeviceInfo};

use crate::endpoint::{Backend, DevicePeriods, Endpoint, EnginePeriods, Flow};
use crate::format::{Encoding, WireFormat};
use crate::{WasapiError, WasapiErrorKind};

/// One scripted endpoint: 48 kHz stereo float mix format, 10 ms and 3 ms periods.
#[derive(Debug, Clone)]
pub(crate) struct MockEndpoint {
    pub(crate) id: &'static str,
    pub(crate) flow: Flow,
    pub(crate) mix: WireFormat,
    /// The encodings and rates exclusive mode takes, or the `HRESULT` it always fails with.
    pub(crate) exclusive: Result<Vec<(Encoding, u32)>, u32>,
    pub(crate) device: DevicePeriods,
    pub(crate) engine: EnginePeriods,
}

impl MockEndpoint {
    pub(crate) fn new(id: &'static str, flow: Flow) -> Self {
        MockEndpoint {
            id,
            flow,
            mix: WireFormat {
                encoding: Encoding::F32,
                channels: 2,
                rate: 48_000,
                speakers: 3,
            },
            exclusive: Ok(vec![(Encoding::I16, 44_100), (Encoding::I16, 48_000)]),
            device: DevicePeriods {
                default: 100_000,
                minimum: 30_000,
            },
            engine: EnginePeriods {
                default: 480,
                fundamental: 48,
                minimum: 144,
                maximum: 480,
            },
        }
    }
}

impl Endpoint for MockEndpoint {
    fn info(&self) -> Result<DeviceInfo, WasapiError> {
        let name = format!("{} name", self.id);
        Ok(DeviceInfo::new(DeviceId::new(self.id), name))
    }

    fn flow(&self) -> Result<Flow, WasapiError> {
        Ok(self.flow)
    }

    fn mix_format(&self) -> Result<WireFormat, WasapiError> {
        Ok(self.mix)
    }

    fn accepts_exclusive(&self, format: &WireFormat) -> Result<bool, WasapiError> {
        assert_eq!(format.channels, self.mix.channels);
        match &self.exclusive {
            Ok(accepted) => Ok(accepted.contains(&(format.encoding, format.rate))),
            Err(hr) => Err(WasapiError::from_hresult("IsFormatSupported", *hr as i32)),
        }
    }

    fn device_periods(&self) -> Result<DevicePeriods, WasapiError> {
        Ok(self.device)
    }

    fn engine_periods(&self, format: &WireFormat) -> Result<EnginePeriods, WasapiError> {
        assert_eq!(
            *format, self.mix,
            "the engine range is read for the mix format"
        );
        Ok(self.engine)
    }
}

thread_local! {
    static INSIDE_RUN: Cell<bool> = const { Cell::new(false) };
}

/// Scripted endpoints. Checks that the device logic makes its calls inside `run`.
#[derive(Default)]
pub(crate) struct MockBackend {
    pub(crate) endpoints: Vec<MockEndpoint>,
    pub(crate) default_render: Option<&'static str>,
    /// When set, every call fails with this `HRESULT`.
    pub(crate) broken: Option<u32>,
}

impl MockBackend {
    fn check(&self) -> Result<(), WasapiError> {
        assert!(INSIDE_RUN.get(), "called outside Backend::run");
        match self.broken {
            Some(hr) => Err(WasapiError::from_hresult("mock", hr as i32)),
            None => Ok(()),
        }
    }
}

impl Backend for MockBackend {
    type Endpoint = MockEndpoint;

    fn run<R: Send>(
        &self,
        f: impl FnOnce(&Self) -> Result<R, WasapiError> + Send,
    ) -> Result<R, WasapiError> {
        INSIDE_RUN.set(true);
        let result = f(self);
        INSIDE_RUN.set(false);
        result
    }

    fn list(&self, flow: Flow) -> Result<Vec<DeviceInfo>, WasapiError> {
        self.check()?;
        let matching = self.endpoints.iter().filter(|e| e.flow == flow);
        matching.map(Endpoint::info).collect()
    }

    fn default_render(&self) -> Result<Option<DeviceId>, WasapiError> {
        self.check()?;
        Ok(self.default_render.map(DeviceId::new))
    }

    fn endpoint(&self, id: &DeviceId) -> Result<MockEndpoint, WasapiError> {
        self.check()?;
        let found = self.endpoints.iter().find(|e| e.id == id.as_str());
        let kind = WasapiErrorKind::Contract(DeviceError::NotFound);
        found.cloned().ok_or(WasapiError::new(kind, "mock"))
    }
}
