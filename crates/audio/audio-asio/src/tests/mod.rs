// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Unit tests, on every OS. `mock` plays the driver.

mod caps;
mod errors;
#[cfg(all(windows, feature = "asio-sdk"))]
mod lab;
mod messages;
mod mock;
mod open;
mod probe;
mod sample;
mod stream;

use std::sync::{Arc, Mutex};

use mock::{MockCatalog, MockDriver, Script};
use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_device_api::{AudioCallback, AudioDeviceSetup, ChannelMask, DeviceId, DeviceRtCtx};
use syrp_loop_api::{ManualLoop, MessageLoop};

use crate::driver::{AsioDriver, Catalog, Direction};
use crate::host::{Claim, Engine, HOST, Plan, Watcher, lock};
use crate::{AsioDevice, AsioDeviceType};

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

/// A device type over one mock driver called "a", its device and the message loop it uses.
fn device(script: Script) -> (MockDriver, AsioDeviceType, AsioDevice, ManualLoop) {
    let lp = ManualLoop::new();
    let driver = MockDriver::new(script);
    let ty = device_type(vec![("a", driver.clone())], &lp);
    let dev = ty.create_device(&DeviceId::new("a")).unwrap();
    (driver, ty, dev, lp)
}

fn device_type(drivers: Vec<(&'static str, MockDriver)>, lp: &ManualLoop) -> AsioDeviceType {
    AsioDeviceType::with_catalog(Arc::new(MockCatalog(drivers)), lp.task_sender())
}

/// 48 kHz, 4 frames, with these channels.
fn setup(inputs: u64, outputs: u64) -> AudioDeviceSetup {
    AudioDeviceSetup::new(48_000.0, 4)
        .with_inputs(ChannelMask::from_low_bits(inputs))
        .with_outputs(ChannelMask::from_low_bits(outputs))
}

/// An installed engine over a mock driver, without the device around it. The claim is dropped
/// first, so that the engine is gone before its buffers.
struct Rig {
    claim: Claim,
    engine: Arc<Engine>,
    driver: MockDriver,
    _loaded: Box<dyn AsioDriver>,
    _watcher: Watcher,
}

/// 48 kHz, 4 frames, with these input and output channels.
fn rig(script: Script, inputs: &[u32], outputs: &[u32]) -> Rig {
    let id = DeviceId::new("a");
    let types = (inputs.iter().map(|ch| script.inputs[*ch as usize]))
        .chain(outputs.iter().map(|ch| script.outputs[*ch as usize]))
        .collect::<Option<Vec<_>>>()
        .unwrap();
    let channels: Vec<_> = (inputs.iter().map(|ch| (Direction::Input, *ch)))
        .chain(outputs.iter().map(|ch| (Direction::Output, *ch)))
        .collect();
    let driver = MockDriver::new(script);
    let mut loaded = MockCatalog(vec![("a", driver.clone())]).load(&id).unwrap();
    let watcher = Watcher::spawn(|| {}).unwrap();
    let engine = Arc::new(Engine::new(48e3, Arc::default(), watcher.signal()));
    let claim = HOST.claim(&id).unwrap();
    claim.install(Arc::clone(&engine));
    let halves = loaded.create_buffers(&channels, 4).unwrap();
    let ready = loaded.output_ready();
    engine.set_plan(Plan::new(4, inputs.len() as u32, halves, types, ready));
    Rig {
        claim,
        engine,
        driver,
        _loaded: loaded,
        _watcher: watcher,
    }
}

/// What happened to a [`Probe`].
type Log = Arc<Mutex<Vec<&'static str>>>;

/// A callback that logs everything but `process`, and runs `f` there.
struct Probe<F> {
    log: Log,
    f: F,
}

impl<F> AudioCallback for Probe<F>
where
    F: FnMut(AudioBlock<'_, f32>, AudioBlockMut<'_, f32>, &mut DeviceRtCtx<'_>) + Send + 'static,
{
    fn about_to_start(&mut self, _: &AudioDeviceSetup) {
        lock(&self.log).push("about_to_start");
    }

    fn process(
        &mut self,
        input: AudioBlock<'_, f32>,
        output: AudioBlockMut<'_, f32>,
        rt: &mut DeviceRtCtx<'_>,
    ) {
        (self.f)(input, output, rt);
    }

    fn stopped(&mut self) {
        lock(&self.log).push("stopped");
    }
}

/// A [`Probe`] that fills every output with 0.5.
fn half_scale(log: &Log) -> Box<dyn AudioCallback> {
    Box::new(Probe {
        log: Arc::clone(log),
        f: |_: AudioBlock<'_, f32>, mut out: AudioBlockMut<'_, f32>, _: &mut DeviceRtCtx<'_>| {
            out.fill(0.5);
        },
    })
}
