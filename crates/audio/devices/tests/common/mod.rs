// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Fake backends the tests keep a hand on, and a callback that logs what happens to it.
#![allow(dead_code)] // each test binary uses its own part

use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_device_api::fake::{FakeAudioDevice, FakeAudioDeviceType, FakeAudioDriver, FakeAudioSpec};
use syrp_device_api::{
    AudioCallback, AudioDevice, AudioDeviceSetup, AudioDeviceType, DeviceChangeNotifier,
    DeviceError, DeviceId, DeviceInfo, DeviceRtCtx,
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
    /// Whether devices created from now on know their xruns.
    pub counts_xruns: Rc<Cell<bool>>,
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
        Backend {
            name,
            fake,
            driver,
            counts_xruns: Rc::new(Cell::new(true)),
        }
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
        Ok(match self.counts_xruns.get() {
            true => Box::new(device),
            false => Box::new(Uncounted(device)),
        })
    }
    fn set_change_notifier(&self, notifier: Option<DeviceChangeNotifier>) {
        self.fake.set_change_notifier(notifier);
    }
}

/// A device that cannot count its xruns.
struct Uncounted(FakeAudioDevice);

impl AudioDevice for Uncounted {
    fn xrun_count(&self) -> Option<u64> {
        None
    }
    fn info(&self) -> &DeviceInfo {
        self.0.info()
    }
    fn input_channel_names(&self) -> Vec<String> {
        self.0.input_channel_names()
    }
    fn output_channel_names(&self) -> Vec<String> {
        self.0.output_channel_names()
    }
    fn available_sample_rates(&self) -> Vec<f64> {
        self.0.available_sample_rates()
    }
    fn available_buffer_sizes(&self) -> Vec<u32> {
        self.0.available_buffer_sizes()
    }
    fn open(&mut self, setup: &AudioDeviceSetup) -> Result<(), DeviceError> {
        self.0.open(setup)
    }
    fn close(&mut self) {
        self.0.close();
    }
    fn current_setup(&self) -> Option<AudioDeviceSetup> {
        self.0.current_setup()
    }
    fn start(&mut self, callback: Box<dyn AudioCallback>) -> Result<(), DeviceError> {
        self.0.start(callback)
    }
    fn stop(&mut self) -> Option<Box<dyn AudioCallback>> {
        self.0.stop()
    }
    fn is_running(&self) -> bool {
        self.0.is_running()
    }
    fn input_latency(&self) -> u32 {
        self.0.input_latency()
    }
    fn output_latency(&self) -> u32 {
        self.0.output_latency()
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

/// Adds `level` to every output and logs its start (with the buffer size) and stop.
pub struct Probe {
    pub level: f32,
    pub log: Log,
}

pub type Log = Arc<Mutex<Vec<String>>>;

impl Probe {
    pub fn new(level: f32) -> (Box<Self>, Log) {
        let log = Log::default();
        let probe = Probe {
            level,
            log: Arc::clone(&log),
        };
        (Box::new(probe), log)
    }
}

pub fn take(log: &Log) -> Vec<String> {
    std::mem::take(&mut *log.lock().unwrap())
}

impl AudioCallback for Probe {
    fn about_to_start(&mut self, setup: &AudioDeviceSetup) {
        let entry = format!("start {}", setup.buffer_size());
        self.log.lock().unwrap().push(entry);
    }
    fn process(
        &mut self,
        _input: AudioBlock<'_, f32>,
        mut output: AudioBlockMut<'_, f32>,
        _rt: &mut DeviceRtCtx<'_>,
    ) {
        for channel in 0..output.channels() {
            output
                .channel_mut(channel)
                .iter_mut()
                .for_each(|y| *y += self.level);
        }
    }
    fn stopped(&mut self) {
        self.log.lock().unwrap().push("stop".into());
    }
}
