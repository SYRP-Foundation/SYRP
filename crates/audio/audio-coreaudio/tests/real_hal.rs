//! Smoke tests against the real HAL. They run on macOS only and assume no particular hardware.
#![cfg(target_os = "macos")]

use std::sync::mpsc::sync_channel;
use std::time::Duration;

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_audio_coreaudio::CoreAudioDeviceType;
use syrp_device_api::{
    AudioDevice, AudioDeviceSetup, AudioDeviceType, ChannelMask, DeviceError, DeviceId, DeviceRtCtx,
};

#[test]
fn b2_real_hal_enumerates_and_describes_every_device() {
    let ty = CoreAudioDeviceType::new().unwrap();
    for info in ty.try_devices().unwrap() {
        let dev = ty.try_create(info.id()).unwrap();
        assert_eq!(dev.info(), &info);
        let (ins, outs) = (dev.input_channel_names(), dev.output_channel_names());
        println!(
            "{info:?}: {ins:?} {outs:?} {:?} {:?} latency {}/{}",
            dev.available_sample_rates(),
            dev.available_buffer_sizes(),
            dev.input_latency(),
            dev.output_latency()
        );
        assert!(!ins.is_empty() || !outs.is_empty());
        assert!(!dev.available_sample_rates().is_empty());
        assert!(!dev.available_buffer_sizes().is_empty());
    }
}

#[test]
fn b2_real_hal_default_device_can_be_created() {
    let ty = CoreAudioDeviceType::new().unwrap();
    match ty.try_default_device().unwrap() {
        Some(id) => assert_eq!(ty.create(&id).unwrap().info().id(), &id),
        None => println!("skipped: this machine has no default output device"),
    }
}

#[test]
fn b2_real_hal_does_not_find_an_unknown_uid() {
    let ty = CoreAudioDeviceType::new().unwrap();
    let missing = ty.create(&DeviceId::new("syrp-no-such-device"));
    assert_eq!(missing.err(), Some(DeviceError::NotFound));
}

#[test]
fn b6_real_hal_runs_fifty_blocks_on_the_default_output() {
    let ty = CoreAudioDeviceType::new().unwrap();
    let Some(id) = ty.try_default_device().unwrap() else {
        println!("skipped: this machine has no output device");
        return;
    };
    let mut dev = ty.try_create(&id).unwrap();
    let (rates, sizes) = (dev.available_sample_rates(), dev.available_buffer_sizes());
    let rate = rates.iter().copied().find(|r| *r == 48e3);
    let size = sizes.iter().copied().find(|s| *s == 512);
    let outputs = ChannelMask::first(dev.output_channel_names().len().min(2) as u32);
    let setup = AudioDeviceSetup::new(rate.unwrap_or(rates[0]), size.unwrap_or(sizes[0]));
    dev.try_open(&setup.with_outputs(outputs)).unwrap();
    let (tx, rx) = sync_channel(50);
    dev.try_start(Box::new(
        move |_: AudioBlock<'_, f32>, o: AudioBlockMut<'_, f32>, rt: &mut DeviceRtCtx<'_>| {
            let _ = tx.try_send((rt.sample_position(), o.channels(), o.frames()));
        },
    ))
    .unwrap();
    let mut end = 0;
    for block in 0..50 {
        let (position, channels, frames) = rx
            .recv_timeout(Duration::from_secs(10))
            .unwrap_or_else(|e| panic!("no block {block}: {e}"));
        assert!(position >= end && channels == outputs.count() as usize);
        assert!((1..=setup.buffer_size() as usize).contains(&frames));
        end = position + frames as u64;
    }
    assert!(dev.is_running() && dev.xrun_count().is_some());
    assert!(dev.stop().is_some());
    dev.close();
    assert!(dev.current_setup().is_none());
}

#[test]
fn b5_real_hal_opens_and_destroys_a_duplex_pair() {
    let ty = CoreAudioDeviceType::new().unwrap();
    let devices = ty.try_devices().unwrap();
    let with = |inputs: bool| {
        devices.iter().map(|i| i.id()).filter(move |id| {
            let dev = CoreAudioDeviceType::new().unwrap().try_create(id).unwrap();
            match inputs {
                true => !dev.input_channel_names().is_empty(),
                false => !dev.output_channel_names().is_empty(),
            }
        })
    };
    let pair = with(true).find_map(|i| with(false).find(|o| *o != i).map(|o| (i, o)));
    let Some((input, output)) = pair else {
        println!("skipped: this machine has no two devices to pair");
        return;
    };
    let mut dev = ty.create_duplex(input, output).unwrap();
    let (rates, sizes) = (dev.available_sample_rates(), dev.available_buffer_sizes());
    let (Some(rate), Some(size)) = (rates.last(), sizes.last()) else {
        println!("skipped: {input} and {output} share no rate or buffer size");
        return;
    };
    let setup = AudioDeviceSetup::new(*rate, *size)
        .with_inputs(ChannelMask::first(1))
        .with_outputs(ChannelMask::first(1));
    dev.try_open(&setup).unwrap();
    assert_eq!(
        ty.try_devices().unwrap(),
        devices,
        "the aggregate is not listed"
    );
    dev.close();
}
