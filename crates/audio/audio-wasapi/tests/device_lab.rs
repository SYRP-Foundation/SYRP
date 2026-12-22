// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Tests that need real hardware: `cargo test -p syrp-audio-wasapi --test device_lab --
//! --ignored --nocapture --test-threads 1`.
//!
//! `SYRP_LAB_OUTPUT` and `SYRP_LAB_INPUT` name the endpoints by a part of their friendly name
//! (default: the default render endpoint and the first capture endpoint). The loopback test
//! needs a cable from the first output channel to the first input channel.
#![cfg(windows)]

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_audio_wasapi::{WasapiDevice, WasapiDeviceType, WasapiMode};
use syrp_device_api::{
    AudioCallback, AudioDevice, AudioDeviceSetup, AudioDeviceType, ChannelMask, DeviceChange,
    DeviceChangeNotifier, DeviceError, DeviceId, DeviceRtCtx,
};
use syrp_loop_api::{ManualLoop, MessageLoop};

const MODES: [WasapiMode; 3] = [
    WasapiMode::Shared,
    WasapiMode::Exclusive,
    WasapiMode::SharedLowLatency,
];

/// The endpoint whose name contains the value of `variable`.
fn named(ty: &WasapiDeviceType, variable: &str) -> Option<DeviceId> {
    let part = std::env::var(variable).ok()?;
    let all = ty.try_devices().expect("listing endpoints");
    let found = all.iter().find(|d| d.name().contains(&part));
    let found = found.unwrap_or_else(|| panic!("no endpoint is named like {part:?}: {all:?}"));
    Some(found.id().clone())
}

fn output(ty: &WasapiDeviceType) -> DeviceId {
    named(ty, "SYRP_LAB_OUTPUT")
        .or_else(|| ty.default_device())
        .expect("a render endpoint")
}

fn input(ty: &WasapiDeviceType) -> DeviceId {
    let first = || {
        let all = ty.try_devices().expect("listing endpoints");
        let mut ids = all.iter().map(|d| d.id().clone());
        ids.find(|id| {
            let device = ty.create_device(id);
            device.is_ok_and(|d| !d.input_channel_names().is_empty())
        })
    };
    named(ty, "SYRP_LAB_INPUT")
        .or_else(first)
        .expect("a capture endpoint")
}

fn wait_until(limit: Duration, done: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    while !done() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

/// Clicks once a second and notes how many frames later each click is heard.
struct Clicks {
    rate: u64,
    /// The position of the last click that has not been heard.
    sent: Option<u64>,
    /// One slot per click; 0 is empty.
    delays: Arc<[AtomicU64; 5]>,
    heard: usize,
}

impl AudioCallback for Clicks {
    fn process(
        &mut self,
        input: AudioBlock<'_, f32>,
        mut output: AudioBlockMut<'_, f32>,
        rt: &mut DeviceRtCtx<'_>,
    ) {
        let start = rt.sample_position();
        for (i, &x) in input.channel(0).iter().enumerate() {
            let now = start + i as u64;
            if let (Some(sent), true) = (self.sent, x.abs() > 0.1)
                && now > sent
            {
                if let Some(slot) = self.delays.get(self.heard) {
                    slot.store(now - sent, Ordering::Release);
                }
                self.heard += 1;
                self.sent = None;
            }
        }
        for (i, y) in output.channel_mut(0).iter_mut().enumerate() {
            let now = start + i as u64;
            // The first second is left for the input to settle.
            if now > 0 && now.is_multiple_of(self.rate) {
                *y = 0.9;
                self.sent = Some(now);
            }
        }
    }
}

#[test]
#[ignore = "device-lab"]
fn b6_lab_reported_latency_matches_a_loopback_cable_within_one_buffer() {
    for mode in MODES {
        let ty = WasapiDeviceType::new(mode);
        let mut device = ty
            .create_duplex(&input(&ty), &output(&ty))
            .expect("creating a duplex device");
        let rate = 48e3;
        assert!(device.available_sample_rates().contains(&rate), "{mode:?}");
        let size = device.available_buffer_sizes()[0];
        let one = ChannelMask::first(1);
        let setup = AudioDeviceSetup::new(rate, size)
            .with_inputs(one)
            .with_outputs(one);
        device.try_open(&setup).expect("opening the devices");
        let delays: Arc<[AtomicU64; 5]> = Arc::default();
        let clicks = Clicks {
            rate: rate as u64,
            sent: None,
            delays: Arc::clone(&delays),
            heard: 0,
        };
        device.start(Box::new(clicks)).expect("starting");
        let last = || delays[4].load(Ordering::Acquire) > 0;
        let all = wait_until(Duration::from_secs(15), last);
        let xruns = device.xrun_count();
        assert!(device.stop().is_some());
        assert!(all, "{mode:?}: heard no clicks; is the cable plugged in?");

        let mut measured = delays.each_ref().map(|d| d.load(Ordering::Acquire));
        measured.sort_unstable();
        let reported = u64::from(device.input_latency() + device.output_latency());
        let buffer = u64::from(device.current_setup().expect("open").buffer_size());
        println!(
            "{mode:?}: measured {measured:?}, reported {reported}, buffer {buffer}, xruns {xruns:?}"
        );
        assert!(measured[2].abs_diff(reported) <= buffer, "{mode:?}");
    }
}

fn play_silence(device: &mut WasapiDevice) -> Arc<AtomicU64> {
    let blocks = Arc::new(AtomicU64::new(0));
    let counter = Arc::clone(&blocks);
    let silence =
        move |_: AudioBlock<'_, f32>, _: AudioBlockMut<'_, f32>, _: &mut DeviceRtCtx<'_>| {
            counter.fetch_add(1, Ordering::Relaxed);
        };
    device.start(Box::new(silence)).expect("starting");
    blocks
}

#[test]
#[ignore = "device-lab"]
fn b6_lab_exclusive_mode_runs_at_every_rate_the_interface_offers() {
    let ty = WasapiDeviceType::new(WasapiMode::Exclusive);
    let mut device = ty.create_device(&output(&ty)).expect("creating the device");
    let (rates, sizes) = (
        device.available_sample_rates(),
        device.available_buffer_sizes(),
    );
    println!("{}: {rates:?} Hz, {sizes:?} frames", device.info().name());
    let (Some(&shortest), Some(&longest)) = (sizes.first(), sizes.last()) else {
        panic!("the interface offers no exclusive format");
    };
    let outputs = ChannelMask::first(device.output_channel_names().len() as u32);
    for rate in rates {
        for size in [shortest, longest] {
            let setup = AudioDeviceSetup::new(rate, size).with_outputs(outputs);
            device
                .try_open(&setup)
                .unwrap_or_else(|e| panic!("{rate} Hz, {size} frames: {e}"));
            let blocks = play_silence(&mut device);
            let ran = wait_until(Duration::from_secs(20), || {
                blocks.load(Ordering::Relaxed) >= 50
            });
            println!(
                "{:?}, xruns {:?}",
                device.current_setup(),
                device.xrun_count()
            );
            assert!(device.stop().is_some() && ran, "{rate} Hz, {size} frames");
        }
    }
}

struct Unplugged(Arc<AtomicBool>);

impl AudioCallback for Unplugged {
    fn process(
        &mut self,
        _: AudioBlock<'_, f32>,
        _: AudioBlockMut<'_, f32>,
        _: &mut DeviceRtCtx<'_>,
    ) {
    }

    fn stopped(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[test]
#[ignore = "device-lab"]
fn b6_lab_unplugging_during_playback_stops_the_device() {
    let ty = WasapiDeviceType::new(WasapiMode::Shared);
    let main_loop = ManualLoop::new();
    let changes = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&changes);
    let notifier = DeviceChangeNotifier::new(main_loop.task_sender(), move |_, c| {
        sink.lock().unwrap().push(c.clone());
    });
    ty.try_set_change_notifier(Some(notifier))
        .expect("registering for notifications");

    let id = output(&ty);
    let mut device = ty.create_device(&id).expect("creating the device");
    let (rate, size) = (
        device.available_sample_rates()[0],
        device.available_buffer_sizes()[0],
    );
    let setup = AudioDeviceSetup::new(rate, size).with_outputs(ChannelMask::first(1));
    device.try_open(&setup).expect("opening the device");
    let stopped = Arc::new(AtomicBool::new(false));
    device
        .start(Box::new(Unplugged(Arc::clone(&stopped))))
        .expect("starting");

    println!("Unplug {} within 60 seconds.", device.info().name());
    let told = wait_until(Duration::from_secs(60), || stopped.load(Ordering::Acquire));
    assert!(told, "the callback was not told");
    assert!(wait_until(Duration::from_secs(5), || !device.is_running()));
    let removed = wait_until(Duration::from_secs(5), || {
        main_loop.run_until_idle().unwrap();
        let removed = DeviceChange::Removed(id.clone());
        changes.lock().unwrap().contains(&removed)
    });
    assert!(removed, "changes: {:?}", changes.lock().unwrap());
    assert!(device.stop().is_some());
    assert_eq!(device.open(&setup), Err(DeviceError::Disconnected));
}
