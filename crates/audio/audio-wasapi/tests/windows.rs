// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Smoke tests against the real Windows endpoints. Hosted CI runners may have none, or a
//! stopped audio service, so these skip with a message instead of asserting a count.
#![cfg(windows)]

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_audio_wasapi::{WasapiDeviceType, WasapiErrorKind, WasapiMode};
use syrp_device_api::{
    AudioDevice, AudioDeviceSetup, AudioDeviceType, ChannelMask, DeviceChangeNotifier, DeviceError,
    DeviceId, DeviceRtCtx,
};
use syrp_loop_api::{ManualLoop, MessageLoop};

const MODES: [WasapiMode; 3] = [
    WasapiMode::Shared,
    WasapiMode::Exclusive,
    WasapiMode::SharedLowLatency,
];

#[test]
fn b6_windows_enumeration_succeeds() {
    for mode in MODES {
        let ty = WasapiDeviceType::new(mode);
        let devices = ty.try_devices().expect("listing endpoints");
        println!("{}: {} endpoints", ty.name(), devices.len());
        let default = ty
            .try_default_device()
            .expect("finding the default endpoint");
        if let Some(id) = default {
            assert!(devices.iter().any(|d| *d.id() == id));
        }
    }
}

#[test]
fn b6_windows_devices_report_what_they_offer() {
    for mode in MODES {
        let ty = WasapiDeviceType::new(mode);
        for info in ty.try_devices().expect("listing endpoints") {
            let device = match ty.create_device(info.id()) {
                Ok(device) => device,
                Err(e) => {
                    println!("skipped {} ({}): {e}", info.name(), ty.name());
                    continue;
                }
            };
            let (rates, sizes) = (
                device.available_sample_rates(),
                device.available_buffer_sizes(),
            );
            println!(
                "{} ({}): {rates:?} Hz, {sizes:?} frames",
                info.name(),
                ty.name()
            );
            assert_eq!(device.info(), &info);
            assert_eq!(rates.is_empty(), sizes.is_empty());
            assert!(mode == WasapiMode::Exclusive || !rates.is_empty());
        }
    }
}

#[test]
fn b6_windows_an_unknown_id_is_not_found() {
    let ty = WasapiDeviceType::new(WasapiMode::Shared);
    for id in [
        "",
        "nope",
        "{0.0.0.00000000}.{00000000-0000-0000-0000-000000000000}",
    ] {
        let e = ty.create_device(&DeviceId::new(id)).unwrap_err();
        let expected = WasapiErrorKind::Contract(DeviceError::NotFound);
        assert_eq!(e.kind(), expected, "{id:?}: {e}");
    }
}

#[test]
fn b6_windows_change_notifications_register_and_unregister() {
    let main_loop = ManualLoop::new();
    let ty = WasapiDeviceType::new(WasapiMode::Shared);
    for _ in 0..3 {
        let print = DeviceChangeNotifier::new(main_loop.task_sender(), |_, c| println!("{c:?}"));
        ty.try_set_change_notifier(Some(print))
            .expect("registering for notifications");
    }
    ty.set_change_notifier(None);
    main_loop.run_until_idle().unwrap();
}

/// Opens `device` at its first rate and size and runs it for 50 blocks. `None` if it cannot
/// be opened here, with the reason printed.
fn run_50_blocks(device: &mut dyn AudioDevice, open: Result<(), String>) -> Option<u64> {
    let name = device.info().name().to_owned();
    if let Err(e) = open {
        println!("skipped {name}: {e}");
        return None;
    }
    let blocks = Arc::new(AtomicU64::new(0));
    let counter = Arc::clone(&blocks);
    let silence =
        move |_: AudioBlock<'_, f32>, _: AudioBlockMut<'_, f32>, _: &mut DeviceRtCtx<'_>| {
            counter.fetch_add(1, Ordering::Relaxed);
        };
    device
        .start(Box::new(silence))
        .expect("starting an open device");
    let deadline = Instant::now() + Duration::from_secs(20);
    while blocks.load(Ordering::Relaxed) < 50 && Instant::now() < deadline {
        assert!(device.is_running(), "{name} stopped by itself");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(device.stop().is_some());
    println!(
        "{name}: {:?}, xruns {:?}",
        device.current_setup(),
        device.xrun_count()
    );
    Some(blocks.load(Ordering::Relaxed))
}

#[test]
fn b6_windows_a_render_endpoint_runs_50_blocks() {
    for mode in MODES {
        let ty = WasapiDeviceType::new(mode);
        let Some(id) = ty
            .try_default_device()
            .expect("finding the default endpoint")
        else {
            println!("skipped {}: no render endpoint", ty.name());
            continue;
        };
        let mut device = match ty.create_device(&id) {
            Ok(device) => device,
            Err(e) => {
                println!("skipped {}: {e}", ty.name());
                continue;
            }
        };
        let rate = device
            .available_sample_rates()
            .into_iter()
            .find(|&r| r >= 44_100.0);
        let size = device.available_buffer_sizes().last().copied();
        let (Some(rate), Some(size)) = (rate, size) else {
            println!("skipped {}: the endpoint offers nothing", ty.name());
            continue;
        };
        let outputs = device.output_channel_names().len() as u32;
        let setup = AudioDeviceSetup::new(rate, size).with_outputs(ChannelMask::first(outputs));
        let open = device.try_open(&setup).map_err(|e| e.to_string());
        if let Some(blocks) = run_50_blocks(&mut device, open) {
            assert!(blocks >= 50, "{}: only {blocks} blocks", ty.name());
        }
    }
}
