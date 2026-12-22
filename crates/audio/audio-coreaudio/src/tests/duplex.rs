//! B5: separate input and output devices as one.

use std::sync::Arc;
use std::time::Duration;

use syrp_device_api::{
    AudioDevice, AudioDeviceSetup, AudioDeviceType, ChannelMask, DeviceError, DeviceId,
};

use crate::hal::{Event, ObjectId};
use crate::mock::{Answer, Cycle, MockDevice, MockHal};
use crate::tests::PATIENT;
use crate::tests::run::{probe, seen};
use crate::{CoreAudioDevice, CoreAudioDeviceType, CoreAudioError};

struct Pair {
    hal: Arc<MockHal>,
    ty: CoreAudioDeviceType,
    mic: ObjectId,
    out: ObjectId,
    dev: CoreAudioDevice,
}

fn id(uid: &str) -> DeviceId {
    DeviceId::new(uid)
}

/// A microphone with two inputs and one output, and an interface with one input and two
/// outputs, after `script` has edited them.
fn pair(script: impl FnOnce(&mut MockDevice, &mut MockDevice)) -> Pair {
    let hal = MockHal::new();
    let mut mic = MockDevice::new("mic", &[2], &[1]);
    let mut out = MockDevice::new("out", &[1], &[2]);
    script(&mut mic, &mut out);
    let (mic, out) = (hal.plug(mic), hal.plug(out));
    let ty = CoreAudioDeviceType::with_hal(hal.clone());
    let mut dev = ty.create_duplex(&id("mic"), &id("out")).unwrap();
    dev.confirm_timeout = PATIENT;
    Pair {
        hal,
        ty,
        mic,
        out,
        dev,
    }
}

fn setup() -> AudioDeviceSetup {
    AudioDeviceSetup::new(48e3, 64)
        .with_inputs(ChannelMask::first(2))
        .with_outputs(ChannelMask::first(2))
}

/// The object of the newest aggregate, if it still exists.
fn aggregate(hal: &MockHal) -> Option<ObjectId> {
    use crate::hal::Hal;
    hal.find(&hal.aggregates().last()?.uid).unwrap()
}

#[test]
fn b5_a_pair_shows_one_side_of_each_device() {
    let p = pair(|mic, out| {
        mic.ranges = vec![(44_100.0, 44_100.0), (48e3, 48e3)];
        out.ranges = vec![(48e3, 48e3), (96e3, 96e3)];
        (mic.sizes, out.sizes) = ((32, 512), (64, 4096));
        (mic.input.latency, out.output.latency) = (5, 7);
        (mic.size, out.size) = (128, 256);
    });
    assert_eq!(p.dev.info().id(), &id("mic + out"));
    assert_eq!(p.dev.info().name(), "mic name + out name");
    assert_eq!(p.dev.input_channel_names().len(), 2);
    assert_eq!(p.dev.output_channel_names().len(), 2);
    assert_eq!(p.dev.available_sample_rates(), [48e3]);
    assert_eq!(p.dev.available_buffer_sizes(), [64, 128, 256, 512]);
    assert_eq!((p.dev.input_latency(), p.dev.output_latency()), (261, 263));
    assert!(
        p.hal.aggregates().is_empty(),
        "nothing is built before open"
    );
}

#[test]
fn b5_open_builds_an_aggregate_clocked_by_the_output_and_close_destroys_it() {
    let mut p = pair(|_, _| {});
    p.dev.open(&setup()).unwrap();
    let made = p.hal.aggregates();
    assert_eq!(made.len(), 1);
    assert_eq!((&*made[0].output, &*made[0].input), ("out", "mic"));
    let object = aggregate(&p.hal).unwrap();
    for device in [p.mic, p.out, object] {
        assert_eq!(p.hal.with(device, |d| d.rate), Ok(48e3));
    }
    assert_eq!(p.hal.with(object, |d| d.size), Ok(64));
    assert_eq!(
        p.dev.output_latency(),
        1064,
        "the aggregate's own latency counts"
    );
    p.dev.close();
    assert_eq!((aggregate(&p.hal), p.hal.listeners()), (None, 0));
    p.dev.open(&setup()).unwrap();
    let uids: Vec<_> = p.hal.aggregates().into_iter().map(|a| a.uid).collect();
    assert_ne!(uids[0], uids[1]);
    drop(p.dev);
    assert_eq!(aggregate(&p.hal), None);
}

#[test]
fn b5_the_aggregate_is_never_listed_or_created_by_id() {
    let mut p = pair(|_, _| {});
    p.dev.open(&setup()).unwrap();
    let uids: Vec<_> = p.ty.devices().iter().map(|i| i.id().to_string()).collect();
    assert_eq!(uids, ["mic", "out"]);
    let uid = p.hal.aggregates()[0].uid.clone();
    assert_eq!(p.ty.create(&id(&uid)).err(), Some(DeviceError::NotFound));
}

#[test]
fn b5_audio_comes_from_the_input_device_and_goes_to_the_output_device() {
    let mut p = pair(|_, _| {});
    p.dev.open(&setup()).unwrap();
    p.dev.start(probe().0).unwrap();
    let gate = p.hal.running(aggregate(&p.hal).unwrap()).remove(0);
    // The aggregate's streams: the interface's one input and two outputs, then the mic's.
    let mut cycle = Cycle::new(&[1, 2], &[2, 1], 64);
    cycle.run(&gate, Some(0.0));
    assert_eq!(cycle.output[0].0, cycle.input[1].0);
    assert!(cycle.output[1].0.iter().all(|s| *s == 0.0));
}

#[test]
fn b5_open_waits_for_the_aggregate_to_get_its_streams() {
    let mut p = pair(|_, _| {});
    p.hal.on_aggregate(Answer::After(Duration::from_millis(20)));
    p.dev.open(&setup()).unwrap();
    p.dev.close();
    p.hal.on_aggregate(Answer::Never);
    p.dev.confirm_timeout = Duration::from_millis(20);
    let e = p.dev.try_open(&setup()).unwrap_err();
    let setting = "aggregate device";
    assert_eq!(e, CoreAudioError::NotConfirmed { setting });
    assert_eq!((aggregate(&p.hal), p.hal.listeners()), (None, 0));
}

#[test]
fn b5_losing_either_device_stops_the_pair() {
    for lose_mic in [true, false] {
        let mut p = pair(|_, _| {});
        p.dev.open(&setup()).unwrap();
        let (cb, rx) = probe();
        p.dev.start(cb).unwrap();
        p.hal.unplug(if lose_mic { p.mic } else { p.out });
        assert!(!p.dev.is_running() && p.dev.stop().is_some());
        assert_eq!(seen(&rx), ["about_to_start", "stopped"]);
        assert_eq!(p.dev.open(&setup()), Err(DeviceError::Disconnected));
        assert_eq!(aggregate(&p.hal), None);
    }
}

#[test]
fn b5_a_rate_change_on_the_input_device_stops_the_pair_syrp_choice() {
    let mut p = pair(|_, _| {});
    p.dev.open(&setup()).unwrap();
    p.dev.start(probe().0).unwrap();
    p.hal
        .change(p.mic, Event::NominalRate, |d| d.rate = 44_100.0);
    assert!(!p.dev.is_running());
}

#[test]
fn b5_a_pair_needs_an_input_and_an_output_side() {
    let hal = MockHal::new();
    hal.plug(MockDevice::new("mic", &[1], &[]));
    hal.plug(MockDevice::new("out", &[], &[2]));
    hal.plug(MockDevice::new("both", &[2], &[2]));
    let ty = CoreAudioDeviceType::with_hal(hal.clone());
    let missing = CoreAudioError::ChannelsMissing {
        needed: 1,
        available: 0,
    };
    let code = |i, o| ty.create_duplex(&id(i), &id(o)).map(|_| ());
    assert_eq!(code("out", "mic"), Err(missing));
    assert_eq!(code("mic", "gone"), Err(DeviceError::NotFound.into()));
    assert_eq!(code("gone", "out"), Err(DeviceError::NotFound.into()));
    let mut same = ty.create_duplex(&id("both"), &id("both")).unwrap();
    same.open(&setup()).unwrap();
    assert_eq!(same.info().id(), &id("both"));
    assert!(hal.aggregates().is_empty());
}
