// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! An in-memory [`WinMmDriver`] that behaves as WinMM is documented to.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::WindowsMidiError;
use crate::driver::{
    BUFFER_COUNT, ChangeSignal, Direction, InputEvent, InputPort, OutputPort, PortRecord, Result,
    WinMmDriver,
};
use crate::input::InputSink;

pub(crate) const NO_DRIVER: WindowsMidiError = WindowsMidiError::WinMm {
    call: "mock",
    mmresult: 6,
};

#[derive(Default)]
pub(crate) struct State {
    pub(crate) inputs: Vec<PortRecord>,
    pub(crate) outputs: Vec<PortRecord>,
    pub(crate) now: f64,
    /// Every call on a port fails, as when a device was unplugged.
    pub(crate) unplugged: bool,
    /// Buffers are not taken back, as when the refill thread is starved.
    pub(crate) hold_refills: bool,
    pub(crate) sent: Vec<Vec<u8>>,
    pub(crate) queued: VecDeque<usize>,
    /// How many times each buffer was queued.
    pub(crate) uses: [usize; BUFFER_COUNT],
    sink: Option<Arc<InputSink>>,
    signal: Option<Arc<ChangeSignal>>,
}

#[derive(Clone, Default)]
pub(crate) struct Mock(Arc<Mutex<State>>);

pub(crate) fn record(index: u32, interface: Option<&str>, name: &str) -> PortRecord {
    PortRecord {
        index,
        interface: interface.map(Into::into),
        name: name.into(),
    }
}

/// Waits up to ten seconds for `done`, which other threads make true.
pub(crate) fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

impl Mock {
    /// One input and one output, both called `A`.
    pub(crate) fn one_each() -> Self {
        let mock = Mock::default();
        mock.state().inputs = vec![record(0, Some("path-a"), "A")];
        mock.state().outputs = vec![record(0, Some("path-a"), "A")];
        mock
    }

    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    fn handle(&self, event: InputEvent<'_>) {
        let sink = self.state().sink.clone();
        sink.expect("an open input").handle(event);
    }

    pub(crate) fn short(&self, word: u32, millis: u32) {
        self.handle(InputEvent::Short { word, millis });
    }

    /// Returns one buffer holding `bytes`; false if none was queued and they are lost.
    pub(crate) fn long(&self, bytes: &[u8], millis: u32, valid: bool) -> bool {
        let Some(slot) = self.state().queued.pop_front() else {
            return false;
        };
        self.handle(InputEvent::Long {
            slot,
            bytes,
            millis,
            valid,
        });
        true
    }

    /// A SysEx split into buffers of `size` bytes, each waiting for a buffer to be queued.
    pub(crate) fn sysex(&self, bytes: &[u8], size: usize, millis: u32) {
        for part in bytes.chunks(size) {
            // Three: the driver's last buffer going out counts as possible loss, and the
            // refill thread may not have counted the newest one yet.
            self.wait_for_buffers(3);
            assert!(self.long(part, millis, true));
        }
    }

    pub(crate) fn wait_for_buffers(&self, n: usize) {
        wait_until("queued buffers", || self.state().queued.len() >= n);
    }

    pub(crate) fn signal_change(&self) {
        let signal = self.state().signal.clone();
        signal.expect("a watcher")();
    }

    pub(crate) fn is_watched(&self) -> bool {
        self.state().signal.is_some()
    }

    pub(crate) fn has_input(&self) -> bool {
        self.state().sink.is_some()
    }

    fn call(&self) -> Result<MutexGuard<'_, State>> {
        let state = self.state();
        if state.unplugged {
            Err(NO_DRIVER)
        } else {
            Ok(state)
        }
    }
}

impl WinMmDriver for Mock {
    fn ports(&self, direction: Direction) -> Vec<PortRecord> {
        match direction {
            Direction::Input => self.state().inputs.clone(),
            Direction::Output => self.state().outputs.clone(),
        }
    }

    fn now(&self) -> f64 {
        self.state().now
    }

    fn open_input(&self, _index: u32, sink: Arc<InputSink>) -> Result<Arc<dyn InputPort>> {
        self.call()?.sink = Some(sink);
        Ok(Arc::new(MockPort(self.clone())))
    }

    fn open_output(&self, _index: u32) -> Result<Box<dyn OutputPort>> {
        drop(self.call()?);
        Ok(Box::new(MockPort(self.clone())))
    }

    fn watch(&self, signal: ChangeSignal) -> Result<Box<dyn Send>> {
        self.call()?.signal = Some(Arc::new(signal));
        Ok(Box::new(MockWatch(self.clone())))
    }
}

struct MockWatch(Mock);

impl Drop for MockWatch {
    fn drop(&mut self) {
        self.0.state().signal = None;
    }
}

struct MockPort(Mock);

impl InputPort for MockPort {
    fn queue(&self, slot: usize) -> Result<()> {
        let mut state = self.0.call()?;
        if state.hold_refills {
            return Err(NO_DRIVER);
        }
        assert!(!state.queued.contains(&slot), "buffer {slot} queued twice");
        state.queued.push_back(slot);
        state.uses[slot] += 1;
        Ok(())
    }

    fn start(&self) -> Result<()> {
        self.0.call().map(drop)
    }

    fn stop(&self) -> Result<()> {
        self.0.call().map(drop)
    }
}

impl OutputPort for MockPort {
    fn send_short(&mut self, word: u32) -> Result<()> {
        self.0.call()?.sent.push(word.to_le_bytes().to_vec());
        Ok(())
    }

    fn send_long(&mut self, bytes: &[u8]) -> Result<()> {
        self.0.call()?.sent.push(bytes.to_vec());
        Ok(())
    }
}

impl Drop for MockPort {
    fn drop(&mut self) {
        // Closing returns every queued buffer, as `midiInReset` does.
        while self.0.has_input() && self.0.long(&[], 0, true) {}
        let sink = self.0.state().sink.take();
        drop(sink);
    }
}
