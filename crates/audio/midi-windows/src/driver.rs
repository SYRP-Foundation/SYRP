// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The seam between the port logic and WinMM: `winmm` implements it over the OS, `mock` in
//! memory.

use std::sync::Arc;

use crate::WindowsMidiError;
use crate::input::InputSink;

pub(crate) type Result<T> = std::result::Result<T, WindowsMidiError>;

/// SysEx buffers each input keeps with the driver: enough that a burst from a virtual port,
/// far faster than a cable, does not use them up before the refill thread runs.
pub(crate) const BUFFER_COUNT: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    Input,
    Output,
}

/// A port as WinMM lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PortRecord {
    /// WinMM's device number: valid only until the list changes.
    pub(crate) index: u32,
    /// The device interface path, if the driver reports one.
    pub(crate) interface: Option<String>,
    /// The name in the device capabilities.
    pub(crate) name: String,
}

/// What a driver reports to an [`InputSink`], on its callback thread.
#[derive(Debug, Clone, Copy)]
pub(crate) enum InputEvent<'a> {
    Short {
        word: u32,
        millis: u32,
    },
    /// Buffer `slot` came back holding `bytes`; `valid` is false for a broken SysEx.
    Long {
        slot: usize,
        bytes: &'a [u8],
        millis: u32,
        valid: bool,
    },
}

/// Called, from any thread, when some device arrived or left.
pub(crate) type ChangeSignal = Box<dyn Fn() + Send + Sync>;

pub(crate) trait WinMmDriver: Send + Sync {
    /// Lists the ports present now.
    fn ports(&self, direction: Direction) -> Vec<PortRecord>;
    /// Seconds on the performance counter.
    fn now(&self) -> f64;
    /// Opens an input, stopped, with `BUFFER_COUNT` prepared buffers, none queued.
    fn open_input(&self, index: u32, sink: Arc<InputSink>) -> Result<Arc<dyn InputPort>>;
    fn open_output(&self, index: u32) -> Result<Box<dyn OutputPort>>;
    /// Calls `signal` on device changes until the returned guard is dropped. The drop waits
    /// for a running call.
    fn watch(&self, signal: ChangeSignal) -> Result<Box<dyn Send>>;
}

/// An open input. Dropping it returns the buffers and closes it. None of this may be called
/// from inside an [`InputSink::handle`] call.
pub(crate) trait InputPort: Send + Sync {
    /// Gives buffer `slot` to the driver to fill.
    fn queue(&self, slot: usize) -> Result<()>;
    /// Starts input; the driver's timestamps count from here.
    fn start(&self) -> Result<()>;
    fn stop(&self) -> Result<()>;
}

/// An open output. Dropping it closes it.
pub(crate) trait OutputPort: Send {
    fn send_short(&mut self, word: u32) -> Result<()>;
    /// Sends one SysEx, returning when the driver is done with it.
    fn send_long(&mut self, bytes: &[u8]) -> Result<()>;
}
