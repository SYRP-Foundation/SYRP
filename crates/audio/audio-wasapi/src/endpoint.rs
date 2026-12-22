// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The seam between the device logic and Windows: `com.rs` implements it with MMDevice and
//! WASAPI, `mock.rs` with scripted endpoints.

use syrp_device_api::{DeviceId, DeviceInfo};

use crate::format::WireFormat;
use crate::watch::Listener;
use crate::{WasapiError, WasapiErrorKind};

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
/// Every method but `run` must be called on an attached thread, which for Windows is one that
/// has joined a COM apartment.
pub(crate) trait Backend: Send + Sync + 'static {
    type Endpoint: Endpoint;

    /// Keeps a thread ready for endpoint calls until dropped.
    type Attachment;

    /// Keeps endpoint events coming until dropped, on the thread that made it.
    type Registration;

    /// Readies the current thread. Only for threads this crate started.
    fn attach(&self) -> Result<Self::Attachment, WasapiError>;

    /// Runs `f` on a short-lived attached thread, so that the caller's thread is left alone.
    fn run<R: Send>(
        &self,
        f: impl FnOnce(&Self) -> Result<R, WasapiError> + Send,
    ) -> Result<R, WasapiError> {
        std::thread::scope(|scope| {
            let worker = std::thread::Builder::new()
                .name("syrp-wasapi-query".into())
                .spawn_scoped(scope, || {
                    let _attachment = self.attach()?;
                    f(self)
                })
                .map_err(|_| WasapiError::new(WasapiErrorKind::ThreadFailed, "query"))?;
            worker
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        })
    }

    /// The active endpoints that flow `flow`.
    fn list(&self, flow: Flow) -> Result<Vec<DeviceInfo>, WasapiError>;

    /// The console default render endpoint, or `None` when there is no active one.
    fn default_render(&self) -> Result<Option<DeviceId>, WasapiError>;

    /// Opens a handle to the active endpoint `id`.
    fn endpoint(&self, id: &DeviceId) -> Result<Self::Endpoint, WasapiError>;

    /// Tells `listener` about endpoint changes from now on.
    fn watch(&self, listener: Listener) -> Result<Self::Registration, WasapiError>;
}

/// How a stream shares its endpoint, with its period in frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sharing {
    /// The engine at its default period, converting the rate if it is not the mix rate. The
    /// buffer holds at least `buffer` frames.
    Engine { buffer: u32 },
    /// The engine at a chosen period (`IAudioClient3`), in the mix format.
    LowLatency { period: u32 },
    /// The endpoint alone. The driver may align the period up.
    Exclusive { period: u32 },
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

/// An endpoint that can open streams.
pub(crate) trait Streaming: Endpoint {
    type Stream: Stream;

    /// Opens an event-driven stream, stopped and empty.
    fn open(&self, format: &WireFormat, sharing: Sharing) -> Result<Self::Stream, WasapiError>;
}

/// A run of captured frames, valid until the closure that gets it returns.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Packet<'a> {
    pub(crate) wire: &'a [u8],
    pub(crate) frames: u32,
    /// The stream position of the first frame, in frames.
    pub(crate) position: u64,
    /// The packet does not follow on from the one before it.
    pub(crate) discontinuity: bool,
    /// Treat the frames as silence whatever `wire` holds.
    pub(crate) silent: bool,
}

/// One open stream. It stays on the thread that opened it, and no method allocates.
pub(crate) trait Stream {
    /// The endpoint buffer's size in frames.
    fn capacity(&self) -> u32;

    /// The stream latency Windows reports, in 100 ns units.
    fn latency(&self) -> Result<i64, WasapiError>;

    fn start(&mut self) -> Result<(), WasapiError>;

    /// Stops and empties the stream, so that it can start again.
    fn stop(&mut self) -> Result<(), WasapiError>;

    /// Blocks until the buffer event is signalled (`true`) or a timeout passes (`false`).
    fn wait(&mut self) -> Result<bool, WasapiError>;

    /// A monotonic clock, in 100 ns units.
    fn now(&self) -> u64;

    /// Frames waiting in the endpoint buffer. Fails once the endpoint is gone.
    fn padding(&self) -> Result<u32, WasapiError>;

    /// Queues `frames` frames that `fill` writes. `false` if Windows had no buffer to give.
    fn write(&mut self, frames: u32, fill: impl FnOnce(&mut [u8])) -> Result<bool, WasapiError>;

    /// Hands the next captured packet to `take`. `false` if none is waiting.
    fn read(&mut self, take: impl FnOnce(Packet<'_>)) -> Result<bool, WasapiError>;
}
