// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Fake backends the tests keep a hand on.
#![allow(dead_code)] // each test binary uses its own part

use std::rc::Rc;
use std::sync::Mutex;

use syrp_device_api::fake::{FakeAudioDeviceType, FakeAudioDriver, FakeAudioSpec};
use syrp_device_api::{
    AudioDevice, AudioDeviceType, DeviceChangeNotifier, DeviceError, DeviceId, DeviceInfo,
};
use syrp_devices::AudioDeviceManager;
use syrp_loop_api::{ManualLoop, MessageLoop, MessageThread};

pub const SECOND: &str = "Second";

/// A fake backend under a name of its own. Clones are the same backend.
#[derive(Clone)]
pub struct Backend {
    name: &'static str,
    pub fake: Rc<FakeAudioDeviceType>,
    driver: Rc<Mutex<Option<FakeAudioDriver>>>,
}

impl Backend {
    /// Each device is a name, its input channels and its output channels.
    pub fn new(name: &'static str, devices: &[(&str, u32, u32)]) -> Self {
        let fake = FakeAudioDeviceType::new();
        for &(name, inputs, outputs) in devices {
            fake.add_device(FakeAudioSpec::new(name, inputs, outputs));
        }
        let fake = Rc::new(fake);
        let driver = Rc::default();
        Backend { name, fake, driver }
    }

    /// The audio thread of the device created last.
    pub fn driver(&self) -> FakeAudioDriver {
        self.driver
            .lock()
            .unwrap()
            .clone()
            .expect("no device was created")
    }

    pub fn plug(&self, name: &str, inputs: u32, outputs: u32) {
        self.fake
            .add_device(FakeAudioSpec::new(name, inputs, outputs));
    }

    pub fn unplug(&self, name: &str) {
        assert!(self.fake.remove_device(&id(name)));
    }
}

impl AudioDeviceType for Backend {
    fn name(&self) -> &str {
        self.name
    }
    fn devices(&self) -> Vec<DeviceInfo> {
        self.fake.devices()
    }
    fn default_device(&self) -> Option<DeviceId> {
        self.fake.default_device()
    }
    fn create(&self, id: &DeviceId) -> Result<Box<dyn AudioDevice>, DeviceError> {
        let device = self.fake.create_fake(id)?;
        *self.driver.lock().unwrap() = Some(device.driver());
        Ok(Box::new(device))
    }
    fn set_change_notifier(&self, notifier: Option<DeviceChangeNotifier>) {
        self.fake.set_change_notifier(notifier);
    }
}

/// The id a fake device of that name has.
pub fn id(name: &str) -> DeviceId {
    DeviceId::new(format!("fake:{name}"))
}

/// Runs `test` on the message thread with a manager that has `backends`.
pub fn with_manager(lp: &ManualLoop, backends: &[&Backend]) -> AudioDeviceManager {
    lp.with_token(|mt| {
        let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
        for &backend in backends {
            manager
                .add_device_type(mt, Box::new(backend.clone()))
                .unwrap();
        }
        manager
    })
}

/// The name of the open device.
pub fn open_device(manager: &AudioDeviceManager, mt: &MessageThread<'_>) -> Option<String> {
    let device = manager.current_device(mt)?;
    assert!(device.is_running());
    Some(device.info().name().to_owned())
}
