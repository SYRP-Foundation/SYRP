// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The seam between device logic and an ASIO driver.
//!
//! Device logic calls [`AsioDriver`] and receives the driver's calls through
//! the host (the next increment). Nothing here comes from the ASIO SDK: the SDK's constants and
//! structures are translated to these types inside `src/sdk/`.

use std::ptr::NonNull;

use syrp_device_api::{DeviceId, DeviceInfo};

use crate::error::AsioError;
use crate::sample::SampleType;

/// Which way audio flows through a channel, seen from the application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    Input,
    Output,
}

/// One channel as the driver describes it. `sample_type` is `None` for a type this crate
/// cannot convert (the one-bit DSD types).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Channel {
    pub(crate) name: String,
    pub(crate) sample_type: Option<SampleType>,
}

/// The driver's buffer sizes in frames. A `granularity` of -1 means powers of two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BufferLimits {
    pub(crate) min: i32,
    pub(crate) max: i32,
    pub(crate) preferred: i32,
    pub(crate) granularity: i32,
}

/// The two halves of one channel's double buffer, in the driver's memory.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Halves(pub(crate) [NonNull<u8>; 2]);

// SAFETY: the pointers are only addresses here. They are dereferenced in one place,
// `Engine::buffer_switch`, whose claim admits one thread at a time.
unsafe impl Send for Halves {}
// SAFETY: as for `Send`; a shared `Halves` can only be copied.
unsafe impl Sync for Halves {}

/// Tells the driver that the output half is filled. Called on the audio thread.
pub(crate) type OutputReady = Box<dyn Fn() + Send + Sync>;

/// One loaded driver. Dropping it unloads the driver.
///
/// Methods may be called from any thread but the driver's own; the implementation gets them to
/// the thread the driver expects.
pub(crate) trait AsioDriver: Send {
    /// Initialises the driver. Called once, before every other method.
    fn init(&mut self) -> Result<(), AsioError>;
    /// The number of input and output channels.
    fn channel_counts(&mut self) -> Result<(u32, u32), AsioError>;
    fn channel(&mut self, direction: Direction, index: u32) -> Result<Channel, AsioError>;
    fn buffer_limits(&mut self) -> Result<BufferLimits, AsioError>;
    /// Input and output latency in frames, for the buffers that exist now if there are any.
    fn latencies(&mut self) -> Result<(u32, u32), AsioError>;
    fn supports_rate(&mut self, rate: f64) -> bool;
    fn sample_rate(&mut self) -> Result<f64, AsioError>;
    fn set_sample_rate(&mut self, rate: f64) -> Result<(), AsioError>;
    /// Allocates double buffers of `frames` frames, one per entry of `channels` and in that
    /// order. Every half stays valid for `frames` samples of its channel's type until
    /// `dispose_buffers` or drop. From here on the driver may call the host.
    fn create_buffers(
        &mut self,
        channels: &[(Direction, u32)],
        frames: u32,
    ) -> Result<Vec<Halves>, AsioError>;
    /// Frees the buffers. Does nothing if there are none.
    fn dispose_buffers(&mut self);
    /// The output-ready signal, or `None` if the driver does not use it. Valid until drop.
    fn output_ready(&mut self) -> Option<OutputReady>;
    fn start(&mut self) -> Result<(), AsioError>;
    /// Stops the driver. No buffer switch starts after it returns.
    fn stop(&mut self) -> Result<(), AsioError>;
    /// Opens the driver's own settings window. May block until the user closes it.
    fn control_panel(&mut self) -> Result<(), AsioError>;
}

/// Where drivers come from: the Windows registry, or a script in tests.
pub(crate) trait Catalog: Send + Sync {
    /// The installed drivers. Loads none of them.
    fn drivers(&self) -> Vec<DeviceInfo>;
    /// Loads a driver without initialising it.
    fn load(&self, id: &DeviceId) -> Result<Box<dyn AsioDriver>, AsioError>;
}
