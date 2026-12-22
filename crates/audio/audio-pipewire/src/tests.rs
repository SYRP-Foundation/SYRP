//! Behaviour tests; they run on every OS.

use std::sync::{Arc, Mutex};

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_device_api::{AudioDeviceSetup, ChannelMask, DeviceError, DeviceRtCtx};
use syrp_error::Diagnostic;
use syrp_rt::{GuardedAllocator, no_alloc};

use crate::PipeWireError;
use crate::engine::Engine;
use crate::seam::{Clock, PortIo, lock};

#[global_allocator]
static ALLOC: GuardedAllocator = GuardedAllocator;

#[test]
fn b1_every_error_code_is_catalogued() {
    let text = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../errors/device.toml"
    ));
    let errors = [
        PipeWireError::Unavailable,
        PipeWireError::DaemonNotRunning,
        PipeWireError::Timeout { step: "x" },
        PipeWireError::NodeRefused,
        PipeWireError::LinkFailed,
    ];
    for (i, e) in errors.iter().enumerate() {
        assert_eq!(e.code().as_str(), format!("SYRP-DEVICE-{:04}", 550 + i));
        assert!(text.contains(&format!("code = \"{}\"", e.code())), "{e:?}");
        assert!(!e.to_string().is_empty());
    }
    let wrapped = PipeWireError::from(DeviceError::UnsupportedSetup);
    assert_eq!(wrapped.code().as_str(), "SYRP-DEVICE-0002");
    assert_eq!(DeviceError::from(wrapped), DeviceError::UnsupportedSetup);
}

/// One input and one output port.
struct Io([f32; 150], [f32; 150]);

impl PortIo for Io {
    fn read(&self, _: usize, offset: usize, dst: &mut [f32]) {
        dst.copy_from_slice(&self.0[offset..offset + dst.len()]);
    }
    fn write(&mut self, _: usize, offset: usize, src: &[f32]) {
        self.1[offset..offset + src.len()].copy_from_slice(src);
    }
    fn silence(&mut self) {
        self.1.fill(0.0);
    }
}

#[test]
fn b4_the_engine_splits_long_cycles_and_refuses_another_rate_without_allocating() {
    let blocks = Arc::new(Mutex::new(Vec::with_capacity(8)));
    let seen = blocks.clone();
    let callback =
        move |i: AudioBlock<'_, f32>, mut o: AudioBlockMut<'_, f32>, rt: &mut DeviceRtCtx<'_>| {
            lock(&seen).push((rt.sample_position(), i.frames()));
            o.channel_mut(0).copy_from_slice(i.channel(0));
        };
    let setup = AudioDeviceSetup::new(48e3, 64)
        .with_inputs(ChannelMask::first(1))
        .with_outputs(ChannelMask::first(1));
    let clock = |rate| Clock {
        rate,
        frames: 150,
        ..Clock::default()
    };
    let engine = Engine::new();
    let mut io = Io(std::array::from_fn(|i| i as f32 + 1.0), [9.0; 150]);
    assert!(no_alloc(|| engine.process(clock(48_000), &mut io)));
    assert_eq!(io.1, [0.0; 150], "silence without a callback");
    engine.start(Box::new(callback), &setup).unwrap();
    assert!(no_alloc(|| engine.process(clock(48_000), &mut io)));
    assert_eq!(io.1, io.0);
    assert!(!no_alloc(|| engine.process(clock(44_100), &mut io)));
    assert_eq!(io.1, [0.0; 150]);
    assert_eq!(*lock(&blocks), [(0, 64), (64, 64), (128, 22)]);
    assert_eq!(engine.granted(), Some((44_100, 150, 3)));
    assert!(engine.take().is_some() && !engine.is_running());
}
