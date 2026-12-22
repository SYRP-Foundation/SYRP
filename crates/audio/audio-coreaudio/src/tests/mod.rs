//! The device logic against [`MockHal`](crate::mock::MockHal), on every OS.

use std::sync::Arc;
use std::time::Duration;

use syrp_device_api::{AudioDeviceSetup, ChannelMask, DeviceId};

use crate::hal::ObjectId;
use crate::mock::{MockDevice, MockHal};
use crate::{CoreAudioDevice, CoreAudioDeviceType};

mod changes;
mod duplex;
mod enumerate;
mod open;
#[cfg(target_os = "macos")]
mod probe;
mod run;

/// Lets `syrp_rt::no_alloc` abort the test when the IO path touches the allocator.
#[global_allocator]
static ALLOCATOR: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

/// Long enough that a test which has to wait for it is visibly broken.
const PATIENT: Duration = Duration::from_secs(60);

/// A stereo device at 44.1 kHz and 512 frames, after `script` has edited it.
fn device(script: impl FnOnce(&mut MockDevice)) -> (Arc<MockHal>, ObjectId, CoreAudioDevice) {
    let hal = MockHal::new();
    let mut spec = MockDevice::new("io", &[2], &[2]);
    script(&mut spec);
    let id = hal.plug(spec);
    let ty = CoreAudioDeviceType::with_hal(hal.clone());
    let mut dev = ty.try_create(&DeviceId::new("io")).unwrap();
    dev.confirm_timeout = PATIENT;
    (hal, id, dev)
}

fn setup(rate: f64, frames: u32) -> AudioDeviceSetup {
    AudioDeviceSetup::new(rate, frames).with_outputs(ChannelMask::first(2))
}
