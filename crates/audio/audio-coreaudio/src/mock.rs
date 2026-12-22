//! A scripted [`Hal`] for tests on every OS.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::hal::{Direction, Hal, HalError, HalResult, ObjectId};

/// `kAudioHardwareBadObjectError`, what the real HAL answers for an id that has gone.
pub(crate) const BAD_OBJECT: i32 = i32::from_be_bytes(*b"!obj");

/// One side of a scripted device.
#[derive(Clone, Default)]
pub(crate) struct Side {
    /// Channels per stream.
    pub(crate) streams: Vec<u32>,
}

impl Side {
    pub(crate) fn streams(streams: &[u32]) -> Self {
        Side {
            streams: streams.to_vec(),
        }
    }
}

/// A scripted device object.
#[derive(Clone)]
pub(crate) struct MockDevice {
    pub(crate) uid: String,
    pub(crate) name: String,
    pub(crate) input: Side,
    pub(crate) output: Side,
}

impl MockDevice {
    /// A device with these streams on each side.
    pub(crate) fn new(uid: &str, inputs: &[u32], outputs: &[u32]) -> Self {
        MockDevice {
            uid: uid.to_owned(),
            name: format!("{uid} name"),
            input: Side::streams(inputs),
            output: Side::streams(outputs),
        }
    }

    fn side(&self, side: Direction) -> &Side {
        match side {
            Direction::Input => &self.input,
            Direction::Output => &self.output,
        }
    }
}

#[derive(Default)]
struct State {
    devices: Vec<(ObjectId, MockDevice)>,
    default_output: Option<ObjectId>,
    last_id: ObjectId,
    fail_list: Option<i32>,
}

#[derive(Default)]
pub(crate) struct MockHal {
    state: Mutex<State>,
}

impl MockHal {
    pub(crate) fn new() -> Arc<Self> {
        Arc::default()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Plugs `device` in under a fresh object id, as the HAL does on every connection.
    pub(crate) fn plug(&self, device: MockDevice) -> ObjectId {
        let mut st = self.state();
        st.last_id += 1;
        let id = st.last_id;
        st.devices.push((id, device));
        id
    }

    pub(crate) fn unplug(&self, id: ObjectId) {
        self.state().devices.retain(|(d, _)| *d != id);
    }

    pub(crate) fn set_default(&self, id: Option<ObjectId>) {
        self.state().default_output = id;
    }

    /// Makes reading the device list fail with `status`.
    pub(crate) fn fail_list(&self, status: i32) {
        self.state().fail_list = Some(status);
    }

    fn with<T>(&self, id: ObjectId, f: impl FnOnce(&mut MockDevice) -> T) -> HalResult<T> {
        let mut st = self.state();
        let device = st.devices.iter_mut().find(|(d, _)| *d == id);
        device.map(|(_, d)| f(d)).ok_or(HalError {
            operation: "read a mock property",
            status: BAD_OBJECT,
        })
    }
}

impl Hal for MockHal {
    fn devices(&self) -> HalResult<Vec<ObjectId>> {
        let st = self.state();
        match st.fail_list {
            Some(status) => Err(HalError {
                operation: "read the device list",
                status,
            }),
            None => Ok(st.devices.iter().map(|(id, _)| *id).collect()),
        }
    }

    fn default_output(&self) -> HalResult<Option<ObjectId>> {
        Ok(self.state().default_output)
    }

    fn find(&self, uid: &str) -> HalResult<Option<ObjectId>> {
        let st = self.state();
        let found = st.devices.iter().find(|(_, d)| d.uid == uid);
        Ok(found.map(|(id, _)| *id))
    }

    fn uid(&self, device: ObjectId) -> HalResult<String> {
        self.with(device, |d| d.uid.clone())
    }

    fn name(&self, device: ObjectId) -> HalResult<String> {
        self.with(device, |d| d.name.clone())
    }

    fn stream_channels(&self, device: ObjectId, side: Direction) -> HalResult<Vec<u32>> {
        self.with(device, |d| d.side(side).streams.clone())
    }
}
