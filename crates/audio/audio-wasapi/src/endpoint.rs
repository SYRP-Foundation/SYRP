// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The seam between the device logic and Windows: `com.rs` implements it with MMDevice and
//! WASAPI, `mock.rs` with scripted endpoints.

use syrp_device_api::{DeviceId, DeviceInfo};

use crate::WasapiError;
use crate::format::WireFormat;

/// Which way audio flows through an endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Flow {
    Render,
    Capture,
}

/// The device periods of an endpoint, in 100 ns units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DevicePeriods {
    pub(crate) default: i64,
    pub(crate) minimum: i64,
}

/// The periods the shared-mode engine can run a format at, in frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EnginePeriods {
    pub(crate) default: u32,
    pub(crate) fundamental: u32,
    pub(crate) minimum: u32,
    pub(crate) maximum: u32,
}

/// The system's audio endpoints.
///
/// Every method but `run` must be called from inside a `run` closure: Windows needs a thread
/// that has joined a COM apartment.
pub(crate) trait Backend: Send + Sync + 'static {
    type Endpoint: Endpoint;

    /// Runs `f` where the other methods, and those of the endpoints, may be called.
    fn run<R: Send>(
        &self,
        f: impl FnOnce(&Self) -> Result<R, WasapiError> + Send,
    ) -> Result<R, WasapiError>;

    /// The active endpoints that flow `flow`.
    fn list(&self, flow: Flow) -> Result<Vec<DeviceInfo>, WasapiError>;

    /// The console default render endpoint, or `None` when there is no active one.
    fn default_render(&self) -> Result<Option<DeviceId>, WasapiError>;

    /// Opens a handle to the active endpoint `id`.
    fn endpoint(&self, id: &DeviceId) -> Result<Self::Endpoint, WasapiError>;
}

/// One audio endpoint.
pub(crate) trait Endpoint {
    fn info(&self) -> Result<DeviceInfo, WasapiError>;

    fn flow(&self) -> Result<Flow, WasapiError>;

    /// The format the shared-mode engine mixes in.
    fn mix_format(&self) -> Result<WireFormat, WasapiError>;

    /// Whether an exclusive stream could run `format`.
    fn accepts_exclusive(&self, format: &WireFormat) -> Result<bool, WasapiError>;

    fn device_periods(&self) -> Result<DevicePeriods, WasapiError>;

    /// The low-latency period range (`IAudioClient3`) for `format`.
    fn engine_periods(&self, format: &WireFormat) -> Result<EnginePeriods, WasapiError>;
}
