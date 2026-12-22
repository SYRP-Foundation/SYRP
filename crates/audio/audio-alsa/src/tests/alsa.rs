// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B4 and B5 on Linux: the real alsa-lib without a sound card, through its `null` and `file`
//! plugins, inotify on a scratch directory, and the device-lab tests that need hardware.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_audio_basics::convert::SampleFormat;
use syrp_device_api::{AudioDevice as _, AudioDeviceSetup, AudioDeviceType as _, ChannelMask};
use syrp_device_api::{DeviceId, DeviceInfo, DeviceRtCtx};

use crate::device::Device;
use crate::linux::Alsa;
use crate::linux::inotify::DirWatch;
use crate::pcm::{FORMATS, PcmSource};
use crate::watch::CardWatch as _;
use crate::{AlsaDevice, AlsaDeviceType, AlsaError};

const PERIOD: usize = 256;
const BLOCKS: usize = 40;
const LONG: Duration = Duration::from_secs(20);

/// A directory of its own for each test, removed at the end.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("syrp-alsa-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn setup() -> AudioDeviceSetup {
    AudioDeviceSetup::new(48_000.0, PERIOD as u32)
}

/// Whole numbers that cover the format's range, both ends included, and are exact as `f32`.
fn pattern(format: SampleFormat) -> Vec<i32> {
    let (bits, step) = match format {
        SampleFormat::Int16 => (16, 1),
        SampleFormat::Int32 => (32, 1 << 8),
        _ => (24, 1),
    };
    let (low, high) = (-(1_i64 << (bits - 1)), (1_i64 << (bits - 1)) - step);
    (0..BLOCKS * PERIOD * 2)
        .map(|n| match n {
            0 => low as i32,
            1 => high as i32,
            // A multiplicative walk over the range.
            _ => {
                let span = (high - low) / step + 1;
                (low + (n as i64 * 7_919_377) % span * step) as i32
            }
        })
        .collect()
}

fn scale(format: SampleFormat) -> f32 {
    match format {
        SampleFormat::Int16 => 32_768.0,
        SampleFormat::Int32 => 2_147_483_648.0,
        _ => 8_388_608.0,
    }
}

/// The bytes ALSA documents for `value` in `format`, written without the crate's converters.
fn bytes(format: SampleFormat, value: i32) -> Vec<u8> {
    let word = value.to_le_bytes();
    match format {
        SampleFormat::Int16 => word[..2].to_vec(),
        SampleFormat::Int24 => word[..3].to_vec(),
        SampleFormat::Float32 => (value as f32 / scale(format)).to_le_bytes().to_vec(),
        _ => word.to_vec(),
    }
}

fn file_device(infile: Option<&Path>, outfile: &Path, format: SampleFormat) -> Device<Alsa> {
    let read = infile.map_or(String::new(), |f| format!("infile \"{}\"", f.display()));
    let config = format!(
        "pcm.test {{ type file slave.pcm {{ type null }} file \"{}\" {read} format raw }}",
        outfile.display()
    );
    let source = Some(PcmSource::Config {
        config,
        name: "test".into(),
    });
    let info = DeviceInfo::new(DeviceId::new("test"), "test");
    let (capture, playback) = if infile.is_some() {
        (source, None)
    } else {
        (None, source)
    };
    let mut device = Device::new(Arc::new(Alsa), info, capture, playback, false);
    device.only_format(format);
    device
}

fn wait_until(mut done: impl FnMut() -> bool) {
    let end = Instant::now() + LONG;
    while !done() {
        assert!(Instant::now() < end, "timed out");
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn b5_playback_through_the_file_plugin_is_exact_in_every_format() {
    let scratch = Scratch::new("playback");
    for format in FORMATS {
        let out = scratch.0.join(format!("{format:?}.raw"));
        let mut device = file_device(None, &out, format);
        device
            .open(&setup().with_outputs(ChannelMask::first(2)))
            .unwrap();
        let (values, scale) = (pattern(format), scale(format));
        let expected: Vec<u8> = values.iter().flat_map(|v| bytes(format, *v)).collect();
        let done = Arc::new(AtomicU64::new(0));
        let blocks = Arc::clone(&done);
        let callback = move |_: AudioBlock<'_, f32>,
                             mut o: AudioBlockMut<'_, f32>,
                             rt: &mut DeviceRtCtx<'_>| {
            let start = rt.sample_position() as usize * 2;
            if let Some(block) = values.get(start..start + PERIOD * 2) {
                for (n, v) in block.iter().enumerate() {
                    o.channel_mut(n % 2)[n / 2] = *v as f32 / scale;
                }
            } else {
                // `null` has no clock: do not fill the disk while the test stops the device.
                thread::sleep(Duration::from_millis(1));
            }
            blocks.fetch_add(1, Ordering::Release);
        };
        device.start(Box::new(callback)).unwrap();
        // Some more blocks push the data through the plugin's own buffer.
        wait_until(|| done.load(Ordering::Acquire) as usize > BLOCKS + 8);
        assert!(device.stop().is_some());
        assert_eq!((device.xruns(), device.last_error()), (0, None));
        device.close();
        let written = fs::read(&out).unwrap();
        let silence = 2 * PERIOD * 2 * format.bytes_per_sample();
        assert!(written[..silence].iter().all(|b| *b == 0), "{format:?}");
        let played = &written[silence..silence + expected.len()];
        assert!(played == expected, "{format:?} is not exact");
    }
}

#[test]
fn b5_capture_through_the_file_plugin_is_exact_in_every_format() {
    let scratch = Scratch::new("capture");
    for format in FORMATS {
        let input = scratch.0.join(format!("{format:?}.raw"));
        let (values, scale) = (pattern(format), scale(format));
        let raw: Vec<u8> = values.iter().flat_map(|v| bytes(format, *v)).collect();
        fs::write(&input, raw).unwrap();
        let mut device = file_device(Some(&input), Path::new("/dev/null"), format);
        device
            .open(&setup().with_inputs(ChannelMask::first(2)))
            .unwrap();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&heard);
        let callback =
            move |i: AudioBlock<'_, f32>, _: AudioBlockMut<'_, f32>, rt: &mut DeviceRtCtx<'_>| {
                if rt.sample_position() as usize >= BLOCKS * PERIOD {
                    return thread::sleep(Duration::from_millis(1));
                }
                let mut heard = sink.lock().unwrap();
                for n in 0..i.frames() {
                    heard.extend([i.channel(0)[n], i.channel(1)[n]]);
                }
            };
        device.start(Box::new(callback)).unwrap();
        wait_until(|| heard.lock().unwrap().len() >= values.len());
        assert!(device.stop().is_some());
        assert_eq!((device.xruns(), device.last_error()), (0, None));
        let expected: Vec<f32> = values.iter().map(|v| *v as f32 / scale).collect();
        assert!(
            *heard.lock().unwrap() == expected,
            "{format:?} is not exact"
        );
    }
}

#[test]
fn b5_the_null_plugin_starts_runs_and_stops_for_100_periods() {
    let config = "pcm.in { type null } pcm.out { type null }";
    let mut device = AlsaDevice::from_config(config, Some("in"), Some("out"));
    let both = setup()
        .with_inputs(ChannelMask::first(2))
        .with_outputs(ChannelMask::first(2));
    device.open(&both).unwrap();
    let done = Arc::new(AtomicU64::new(0));
    for run in 1..=2 {
        let blocks = Arc::clone(&done);
        let callback =
            move |i: AudioBlock<'_, f32>, o: AudioBlockMut<'_, f32>, _: &mut DeviceRtCtx<'_>| {
                assert_eq!((i.channels(), o.channels(), o.frames()), (2, 2, PERIOD));
                blocks.fetch_add(1, Ordering::Release);
            };
        device.start(Box::new(callback)).unwrap();
        wait_until(|| done.load(Ordering::Acquire) >= run * 100);
        assert!(device.is_running());
        assert!(device.stop().is_some());
        assert!(!device.is_running());
    }
    assert_eq!(device.last_error(), None);
}

#[test]
fn b5_configuration_mistakes_are_open_errors() {
    for config in [
        "pcm.out {",
        "pcm.other { type null }",
        "pcm.out { type nonsense }",
    ] {
        let mut device = AlsaDevice::from_config(config, None, Some("out"));
        assert!(device.output_channel_names().is_empty());
        let failed = device.try_open(&setup().with_outputs(ChannelMask::first(2)));
        assert!(failed.is_err(), "{config}");
    }
}

#[test]
fn b2_the_system_list_can_be_read_without_a_sound_card() {
    let alsa = AlsaDeviceType::new();
    let devices = alsa.try_devices().unwrap();
    assert_eq!(devices, alsa.devices());
    assert!(devices.iter().all(|d| d.id().as_str() != "null"));
    let default = alsa.default_device();
    assert_eq!(default.is_none(), devices.is_empty());
}

#[test]
fn b4_inotify_sees_the_sound_directory_and_its_files() {
    let dev = Scratch::new("inotify");
    let mut watch = DirWatch::new(&dev.0).unwrap();
    let (short, snd) = (Duration::from_millis(20), dev.0.join("snd"));
    assert_eq!(watch.wait(short), Ok(false));
    fs::write(dev.0.join("unrelated"), "").unwrap();
    assert_eq!(watch.wait(LONG), Ok(false), "other devices do not count");
    fs::create_dir(&snd).unwrap();
    assert_eq!(watch.wait(LONG), Ok(true));
    fs::write(snd.join("controlC0"), "").unwrap();
    assert_eq!(watch.wait(LONG), Ok(true));
    while watch.wait(short).unwrap() {}
    fs::remove_file(snd.join("controlC0")).unwrap();
    assert_eq!(watch.wait(LONG), Ok(true));
    // The last card takes the directory with it, and the next one brings it back.
    fs::remove_dir(&snd).unwrap();
    while watch.wait(short).unwrap() {}
    fs::create_dir(&snd).unwrap();
    assert_eq!(watch.wait(LONG), Ok(true));
    while watch.wait(short).unwrap() {}
    fs::write(snd.join("controlC1"), "").unwrap();
    assert_eq!(watch.wait(LONG), Ok(true));
}

/// The device the lab machine names, for example `hw:CARD=Loopback,DEV=0`.
fn lab_device() -> AlsaDevice {
    let id = std::env::var("SYRP_LAB_ALSA_DEVICE").expect("set SYRP_LAB_ALSA_DEVICE");
    AlsaDeviceType::new()
        .try_create(&DeviceId::new(id))
        .unwrap()
}

/// Input 1 has to be wired to output 1.
#[test]
#[ignore = "device-lab"]
fn b5_lab_reported_latency_matches_a_hardware_loopback() {
    let mut device = lab_device();
    let mono = ChannelMask::first(1);
    device
        .open(&setup().with_inputs(mono).with_outputs(mono))
        .unwrap();
    let heard = Arc::new(AtomicU64::new(0));
    let found = Arc::clone(&heard);
    let callback =
        move |i: AudioBlock<'_, f32>, mut o: AudioBlockMut<'_, f32>, rt: &mut DeviceRtCtx<'_>| {
            // One click, a second in, once the hardware has settled.
            let (now, click) = (rt.sample_position(), 188 * PERIOD as u64);
            if now == click {
                o.channel_mut(0)[0] = 0.9;
            }
            let at = i.channel(0).iter().position(|s| s.abs() > 0.25);
            if let (true, Some(at), 0) = (now >= click, at, found.load(Ordering::Relaxed)) {
                found.store(now + at as u64 - click, Ordering::Relaxed);
            }
        };
    device.start(Box::new(callback)).unwrap();
    wait_until(|| heard.load(Ordering::Relaxed) != 0);
    let reported = u64::from(device.input_latency() + device.output_latency());
    let measured = heard.load(Ordering::Relaxed);
    assert!(
        measured.abs_diff(reported) <= PERIOD as u64,
        "{measured} but {reported} reported"
    );
}

#[test]
#[ignore = "device-lab"]
fn b5_lab_duplex_on_one_card_runs_without_xruns() {
    let mut device = lab_device();
    let stereo = ChannelMask::first(2);
    device
        .open(&setup().with_inputs(stereo).with_outputs(stereo))
        .unwrap();
    let done = Arc::new(AtomicU64::new(0));
    let blocks = Arc::clone(&done);
    let callback =
        move |_: AudioBlock<'_, f32>, _: AudioBlockMut<'_, f32>, _: &mut DeviceRtCtx<'_>| {
            blocks.fetch_add(1, Ordering::Release);
        };
    device.start(Box::new(callback)).unwrap();
    wait_until(|| done.load(Ordering::Acquire) >= 1_000);
    assert_eq!(device.xrun_count(), Some(0));
}

/// Unplug the device when the test asks for it.
#[test]
#[ignore = "device-lab"]
fn b5_lab_unplugging_a_running_usb_device_stops_it() {
    let mut device = lab_device();
    device
        .open(&setup().with_outputs(ChannelMask::first(2)))
        .unwrap();
    let silence = |_: AudioBlock<'_, f32>, _: AudioBlockMut<'_, f32>, _: &mut DeviceRtCtx<'_>| {};
    device.start(Box::new(silence)).unwrap();
    println!("unplug the device now");
    wait_until(|| !device.is_running());
    assert!(matches!(device.last_error(), Some(AlsaError::Gone { .. })));
    assert!(device.stop().is_some());
}
