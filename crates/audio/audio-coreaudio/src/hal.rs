//! The seam between the device logic and the operating system.
//!
//! Everything above [`Hal`] is plain Rust that runs and is tested on every OS; `mac.rs` is the
//! only implementation that calls Core Audio, and `mock.rs` scripts one for tests.

use crate::CoreAudioError;

/// An `AudioObjectID`. Valid only while the object exists; persistent identity is the UID.
pub(crate) type ObjectId = u32;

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
    /// How many channels each stream buffer on one side carries, in channel order.
    fn stream_channels(&self, device: ObjectId, side: Direction) -> HalResult<Vec<u32>>;
}
