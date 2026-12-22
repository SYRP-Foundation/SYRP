#![allow(clippy::all)]
//! Throwaway probe: never merge.
use crate::CoreAudioDeviceType;
use crate::hal::{Direction, Hal};
use crate::mac::MacHal;
use std::fmt::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;
use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_device_api::{AudioDevice, AudioDeviceSetup, AudioDeviceType, ChannelMask, DeviceRtCtx};

fn state(s: &mut String) {
    let h = MacHal;
    for d in h.devices().unwrap_or_default() {
        let _ = write!(
            s,
            "<{d} {:?} alive={:?} rate={:?} ranges={:?} size={:?} in={:?} out={:?}> ",
            h.uid(d),
            h.is_alive(d),
            h.nominal_rate(d),
            h.rate_ranges(d),
            h.buffer_size(d),
            h.stream_channels(d, Direction::Input),
            h.stream_channels(d, Direction::Output)
        );
    }
}

#[test]
fn probe() {
    let mut s = String::from("PROBE ");
    state(&mut s);
    let ty = CoreAudioDeviceType::new().unwrap();
    let ids: Vec<_> = ty
        .try_devices()
        .unwrap()
        .iter()
        .map(|i| i.id().clone())
        .collect();
    let _ = write!(s, "default={:?} ", ty.try_default_device());
    for id in &ids {
        let mut dev = ty.try_create(id).unwrap();
        let outs = ChannelMask::first(dev.output_channel_names().len().min(2) as u32);
        for rate in dev.available_sample_rates() {
            let r = dev.try_open(&AudioDeviceSetup::new(rate, 512).with_outputs(outs));
            let _ = write!(s, "[{id} open {rate}: {r:?}] ");
        }
        state(&mut s);
        let run = catch_unwind(AssertUnwindSafe(|| {
            let rates = dev.available_sample_rates();
            let rate = rates
                .iter()
                .copied()
                .find(|r| *r == 48e3)
                .unwrap_or(rates[0]);
            let opened = dev.try_open(&AudioDeviceSetup::new(rate, 512).with_outputs(outs));
            let (tx, rx) = std::sync::mpsc::sync_channel(50);
            let started = dev.try_start(Box::new(
                move |_: AudioBlock<'_, f32>,
                      o: AudioBlockMut<'_, f32>,
                      rt: &mut DeviceRtCtx<'_>| {
                    let _ = tx.try_send((rt.sample_position(), o.frames()));
                },
            ));
            let blocks: Vec<_> = (0..50)
                .map_while(|_| rx.recv_timeout(Duration::from_secs(3)).ok())
                .collect();
            format!(
                "{opened:?} {started:?} blocks={} {:?} xruns={:?} running={}",
                blocks.len(),
                &blocks[..blocks.len().min(4)],
                dev.xrun_count(),
                dev.is_running()
            )
        }));
        let _ = write!(s, "[{id} run: {run:?}] ");
        dev.close();
    }
    for i in &ids {
        for o in ids.iter().filter(|o| *o != i) {
            let Ok(mut dev) = ty.create_duplex(i, o) else {
                continue;
            };
            let (rates, sizes) = (dev.available_sample_rates(), dev.available_buffer_sizes());
            if let (Some(r), Some(z)) = (rates.last(), sizes.last()) {
                let x = dev.try_open(
                    &AudioDeviceSetup::new(*r, *z)
                        .with_inputs(ChannelMask::first(1))
                        .with_outputs(ChannelMask::first(1)),
                );
                let _ = write!(s, "[duplex {i}+{o} {r}/{z}: {x:?}] ");
            }
        }
    }
    panic!("{}", s.replace('\n', " "));
}
