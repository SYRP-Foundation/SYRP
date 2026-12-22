//! The seam between the device logic and the operating system.
//!
//! Everything above [`Hal`] is plain Rust that runs and is tested on every OS; `mac.rs` is the
//! only implementation that calls Core Audio, and `mock.rs` scripts one for tests.

use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use crate::CoreAudioError;
use crate::io::IoGate;

/// An `AudioObjectID`. Valid only while the object exists; persistent identity is the UID.
pub(crate) type ObjectId = u32;

/// The object that owns the device list and the default devices.
pub(crate) const SYSTEM_OBJECT: ObjectId = 1;

/// One side of a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    Input,
    Output,
}

/// A HAL call that failed: what it was for and the `OSStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HalError {
    pub(crate) operation: &'static str,
    pub(crate) status: i32,
}

impl From<HalError> for CoreAudioError {
    fn from(e: HalError) -> Self {
        CoreAudioError::Status {
            operation: e.operation,
            status: e.status,
        }
    }
}

pub(crate) type HalResult<T> = Result<T, HalError>;

/// A property whose changes the backend listens for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Event {
    NominalRate,
    BufferSize,
    /// Whether the device still exists.
    Alive,
    /// Of [`SYSTEM_OBJECT`].
    DeviceList,
    /// Of [`SYSTEM_OBJECT`].
    DefaultOutput,
    /// The streams on either side.
    Streams,
}

/// A private aggregate device to build: the output device first, as the clock, then the input
/// device with drift correction.
#[derive(Debug, Clone)]
pub(crate) struct Aggregate {
    pub(crate) uid: String,
    pub(crate) name: String,
    /// The output device's UID.
    pub(crate) output: String,
    /// The input device's UID.
    pub(crate) input: String,
}

/// Runs on a HAL thread when a property may have changed: read the property to find out.
pub(crate) type Listener = Arc<dyn Fn() + Send + Sync>;

/// Something registered with the HAL; dropping it unregisters.
pub(crate) struct Subscription(Option<Box<dyn FnOnce() + Send>>);

impl Subscription {
    pub(crate) fn new(remove: impl FnOnce() + Send + 'static) -> Self {
        Subscription(Some(Box::new(remove)))
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(remove) = self.0.take() {
            remove();
        }
    }
}

/// The parts of the HAL the backend uses. Callable from any thread except the IO thread.
pub(crate) trait Hal: Send + Sync {
    /// Every device object present now.
    fn devices(&self) -> HalResult<Vec<ObjectId>>;
    /// The system default output device.
    fn default_output(&self) -> HalResult<Option<ObjectId>>;
    /// The device whose UID is `uid`.
    fn find(&self, uid: &str) -> HalResult<Option<ObjectId>>;
    /// The persistent identifier.
    fn uid(&self, device: ObjectId) -> HalResult<String>;
    /// The display name.
    fn name(&self, device: ObjectId) -> HalResult<String>;
    /// Whether the device is still there. A HAL error also means that it is not.
    fn is_alive(&self, device: ObjectId) -> HalResult<bool>;
    /// How many channels each stream buffer on one side carries, in channel order.
    fn stream_channels(&self, device: ObjectId, side: Direction) -> HalResult<Vec<u32>>;
    /// The driver's name for channel `channel` (from 0); `None` or empty if it has none.
    fn channel_name(&self, device: ObjectId, side: Direction, channel: u32) -> Option<String>;
    /// The nominal-rate ranges, as (lowest, highest) in Hz; equal ends are one discrete rate.
    fn rate_ranges(&self, device: ObjectId) -> HalResult<Vec<(f64, f64)>>;
    /// The nominal rate the device runs at now, in Hz.
    fn nominal_rate(&self, device: ObjectId) -> HalResult<f64>;
    /// Asks for a nominal rate. It has changed only once [`Event::NominalRate`] says so.
    fn set_nominal_rate(&self, device: ObjectId, rate: f64) -> HalResult<()>;
    /// The smallest and largest IO buffer, in frames.
    fn buffer_size_range(&self, device: ObjectId) -> HalResult<(u32, u32)>;
    /// The current IO buffer size, in frames.
    fn buffer_size(&self, device: ObjectId) -> HalResult<u32>;
    /// Asks for an IO buffer size. It has changed only once [`Event::BufferSize`] says so.
    fn set_buffer_size(&self, device: ObjectId, frames: u32) -> HalResult<()>;
    /// Calls `listener` after every change of one property of `device`. A call already under way
    /// may still finish after the subscription is dropped.
    fn listen(&self, device: ObjectId, event: Event, listener: Listener)
    -> HalResult<Subscription>;
    /// Adds 1 to `counter` on every processor overload.
    fn watch_overloads(
        &self,
        device: ObjectId,
        counter: &'static AtomicU64,
    ) -> HalResult<Subscription>;
    /// Whether every stream on one side carries native 32-bit float samples.
    fn is_float(&self, device: ObjectId, side: Direction) -> HalResult<bool>;
    /// Starts calling `gate` on the HAL's IO thread, once per cycle. Dropping the subscription
    /// stops that; it must not happen on the IO thread.
    fn start_io(&self, device: ObjectId, gate: Arc<IoGate>) -> HalResult<Subscription>;
    /// Creates a device; its streams may appear only later ([`Event::Streams`]).
    fn create_aggregate(&self, aggregate: &Aggregate) -> HalResult<ObjectId>;
    /// Removes a device made by [`create_aggregate`](Self::create_aggregate).
    fn destroy_aggregate(&self, device: ObjectId) -> HalResult<()>;
    /// The latency of the device itself on one side, in frames.
    fn device_latency(&self, device: ObjectId, side: Direction) -> HalResult<u32>;
    /// How close to the hardware's position the HAL may read or write, in frames.
    fn safety_offset(&self, device: ObjectId, side: Direction) -> HalResult<u32>;
    /// The extra latency of each stream on one side, in frames.
    fn stream_latencies(&self, device: ObjectId, side: Direction) -> HalResult<Vec<u32>>;
}
