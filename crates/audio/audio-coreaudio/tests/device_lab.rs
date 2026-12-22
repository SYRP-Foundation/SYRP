//! Hardware tests for the device lab: `cargo test -p syrp-audio-coreaudio --test device_lab --
//! --ignored --test-threads=1` on a Mac set up as each test says.
//!
//! `SYRP_LAB_LOOPBACK`, `SYRP_LAB_INPUT` and `SYRP_LAB_OUTPUT` name devices by UID.
#![cfg(target_os = "macos")]

use std::sync::mpsc::{Receiver, channel, sync_channel};
use std::time::Duration;

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_audio_coreaudio::{CoreAudioDevice, CoreAudioDeviceType};
use syrp_device_api::{
    AudioCallback, AudioDevice, AudioDeviceSetup, ChannelMask, DeviceError, DeviceId, DeviceRtCtx,
};

const FRAMES: u32 = 256;

fn lab(name: &str) -> DeviceId {
    DeviceId::new(std::env::var(name).unwrap_or_else(|_| panic!("set {name} to a device UID")))
}

fn setup() -> AudioDeviceSetup {
    AudioDeviceSetup::new(48e3, FRAMES)
        .with_inputs(ChannelMask::first(1))
        .with_outputs(ChannelMask::first(1))
}

/// Plays a click every half second on output 1 and reports, in frames, how long after each one
/// input 1 first gets loud.
fn round_trips(dev: &mut CoreAudioDevice) -> Receiver<u64> {
    const PERIOD: u64 = 24_000;
    let (tx, rx) = sync_channel(16);
    let mut clicked = None;
    dev.try_start(Box::new(
        move |i: AudioBlock<'_, f32>, mut o: AudioBlockMut<'_, f32>, rt: &mut DeviceRtCtx<'_>| {
            let at = rt.sample_position();
            // Input first: what arrives in this block was played before it.
            if let (Some(sent), Some(f)) =
                (clicked, i.channel(0).iter().position(|s| s.abs() > 0.1))
            {
                clicked = None;
                let _ = tx.try_send(at + f as u64 - sent);
            }
            if at / PERIOD != (at + o.frames() as u64) / PERIOD {
                o.channel_mut(0)[0] = 0.9;
                clicked = Some(at);
            }
        },
    ))
    .unwrap();
    rx
}

/// Needs a cable from output 1 to input 1 of `SYRP_LAB_LOOPBACK`, at unity gain.
#[test]
#[ignore = "device-lab"]
fn b6_lab_reported_latency_is_within_one_buffer_of_a_loopback_cable() {
    let ty = CoreAudioDeviceType::new().unwrap();
    let mut dev = ty.try_create(&lab("SYRP_LAB_LOOPBACK")).unwrap();
    dev.try_open(&setup()).unwrap();
    let reported = u64::from(dev.input_latency() + dev.output_latency());
    let rx = round_trips(&mut dev);
    for _ in 0..8 {
        let measured = rx.recv_timeout(Duration::from_secs(5)).expect("no click");
        println!("measured {measured}, reported {reported}");
        assert!(measured.abs_diff(reported) <= u64::from(FRAMES));
    }
}

/// Unplug `SYRP_LAB_OUTPUT` within a minute of the prompt.
#[test]
#[ignore = "device-lab"]
fn b6_lab_unplugging_during_playback_stops_the_callback() {
    struct Silence(std::sync::mpsc::Sender<()>);
    impl AudioCallback for Silence {
        fn process(
            &mut self,
            _: AudioBlock<'_, f32>,
            _: AudioBlockMut<'_, f32>,
            _: &mut DeviceRtCtx<'_>,
        ) {
        }
        fn stopped(&mut self) {
            let _ = self.0.send(());
        }
    }
    let ty = CoreAudioDeviceType::new().unwrap();
    let mut dev = ty.try_create(&lab("SYRP_LAB_OUTPUT")).unwrap();
    let outputs = AudioDeviceSetup::new(48e3, FRAMES).with_outputs(ChannelMask::first(1));
    dev.try_open(&outputs).unwrap();
    let (tx, rx) = channel();
    dev.try_start(Box::new(Silence(tx))).unwrap();
    println!("unplug the output device now");
    rx.recv_timeout(Duration::from_secs(60))
        .expect("still running");
    assert!(!dev.is_running() && dev.stop().is_some());
    assert_eq!(dev.open(&outputs), Err(DeviceError::Disconnected));
}

/// Needs a cable from output 1 of `SYRP_LAB_OUTPUT` to input 1 of `SYRP_LAB_INPUT`, another
/// device with its own clock. Runs for a minute, so that uncorrected drift would show.
#[test]
#[ignore = "device-lab"]
fn b6_lab_a_two_device_aggregate_keeps_its_latency() {
    let ty = CoreAudioDeviceType::new().unwrap();
    let ids = (lab("SYRP_LAB_INPUT"), lab("SYRP_LAB_OUTPUT"));
    let mut dev = ty.create_duplex(&ids.0, &ids.1).unwrap();
    dev.try_open(&setup()).unwrap();
    println!("reported {}", dev.input_latency() + dev.output_latency());
    let rx = round_trips(&mut dev);
    let first = rx.recv_timeout(Duration::from_secs(5)).expect("no click");
    for _ in 0..120 {
        let now = rx.recv_timeout(Duration::from_secs(5)).expect("no click");
        assert!(now.abs_diff(first) <= 16, "{first} became {now}");
    }
    assert!(dev.is_running());
}
