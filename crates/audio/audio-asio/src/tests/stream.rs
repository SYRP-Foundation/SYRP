// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3: the buffer switch and the one-device claim. B4: the driver's questions.

use std::sync::{Arc, Mutex, mpsc};

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_device_api::{DeviceId, DeviceRtCtx};

use super::mock::{Script, host_turn};
use super::{Log, half_scale, rig};
use crate::AsioErrorKind;
use crate::host::{HOST, Message, Query};
use crate::sample::{Encoding, SampleType};

/// Every type the ASIO documentation defines, apart from one-bit DSD.
fn all_types() -> Vec<SampleType> {
    let containers = [32, 24, 20, 18, 16].map(|bits| Encoding::I32 { bits });
    [Encoding::I16, Encoding::I24, Encoding::F32, Encoding::F64]
        .into_iter()
        .chain(containers)
        .flat_map(|encoding| {
            [false, true].map(|big_endian| SampleType {
                encoding,
                big_endian,
            })
        })
        .collect()
}

#[test]
fn b3_a_switch_converts_active_channels_of_any_type_without_allocating() {
    let _turn = host_turn();
    let types = all_types();
    let mut script = Script::new(0, 0);
    script.inputs = types.iter().copied().map(Some).collect();
    script.outputs = script.inputs.clone();
    script.output_ready = true;
    let all: Vec<u32> = (0..types.len() as u32).collect();
    let rig = rig(script, &all, &all);
    rig.engine.attach(Box::new(
        |input: AudioBlock<'_, f32>, mut out: AudioBlockMut<'_, f32>, _: &mut DeviceRtCtx<'_>| {
            for ch in 0..input.channels() {
                for (o, i) in out.channel_mut(ch).iter_mut().zip(input.channel(ch)) {
                    *o = -i;
                }
            }
        },
    ));
    let samples = [0.5, -0.25, 0.0, 0.125];
    for half in [0, 1] {
        for (ch, ty) in types.iter().enumerate() {
            let mut bytes = vec![0; 4 * ty.bytes()];
            ty.write(&samples, &mut bytes);
            rig.driver.set_input(ch as u32, half, &bytes);
        }
        syrp_rt::no_alloc(|| HOST.buffer_switch(half));
        for (ch, ty) in types.iter().enumerate() {
            let mut back = [9.0; 4];
            ty.read(&rig.driver.output(ch as u32, half), &mut back);
            assert_eq!(back, [-0.5, 0.25, 0.0, -0.125], "{ty:?}");
        }
    }
    assert_eq!(rig.driver.ready_signals(), 2);
}

#[test]
fn b3_block_channels_are_the_active_ones_in_order() {
    let _turn = host_turn();
    let rig = rig(Script::new(4, 4), &[1, 3], &[0, 2]);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    rig.engine.attach(Box::new(
        move |input: AudioBlock<'_, f32>,
              mut out: AudioBlockMut<'_, f32>,
              rt: &mut DeviceRtCtx<'_>| {
            let shape = (input.channels(), out.channels(), out.frames());
            let first = [input.channel(0)[0], input.channel(1)[0]];
            let position = (rt.sample_position(), rt.sample_rate());
            log.lock().unwrap().push((shape, first, position));
            // Channel 1 is left alone and must come out silent.
            out.channel_mut(0).fill(0.75);
        },
    ));
    rig.driver.set_input(1, 0, &0.1_f32.to_le_bytes());
    rig.driver.set_input(3, 0, &0.3_f32.to_le_bytes());
    rig.driver.fill_output(2, 0, 0x11);
    HOST.buffer_switch(0);
    HOST.buffer_switch(1);
    assert_eq!(
        *seen.lock().unwrap(),
        [
            ((2, 2, 4), [0.1, 0.3], (0, 48e3)),
            ((2, 2, 4), [0.0, 0.0], (4, 48e3))
        ]
    );
    assert_eq!(rig.driver.output_f32(0, 0), [0.75; 4]);
    assert_eq!(rig.driver.output_f32(2, 0), [0.0; 4]);
    assert_eq!(rig.driver.ready_signals(), 0, "this driver does not use it");
}

#[test]
fn b3_without_a_callback_outputs_are_silent() {
    let _turn = host_turn();
    let rig = rig(Script::new(0, 1), &[], &[0]);
    let switched = || {
        HOST.buffer_switch(1);
        rig.driver.output_f32(0, 1)
    };
    rig.driver.fill_output(0, 1, 0x3F);
    assert_eq!(switched(), [0.0; 4]);
    rig.engine.attach(half_scale(&Log::default()));
    assert_eq!(switched(), [0.5; 4]);
    assert!(rig.engine.detach().is_some());
    assert_eq!(switched(), [0.0; 4]);
}

#[test]
fn b3_a_switch_with_no_engine_or_a_bad_half_does_nothing() {
    let _turn = host_turn();
    HOST.buffer_switch(0);
    let rig = rig(Script::new(0, 1), &[], &[0]);
    rig.engine.attach(half_scale(&Log::default()));
    HOST.buffer_switch(2);
    rig.claim.uninstall();
    HOST.buffer_switch(0);
    assert_eq!(rig.driver.output_f32(0, 0), [0.0; 4]);
}

#[test]
fn b3_detach_waits_for_the_switch_that_is_running() {
    let _turn = host_turn();
    let rig = rig(Script::new(0, 1), &[], &[0]);
    let (entered_tx, entered) = mpsc::channel();
    let (go, go_rx) = mpsc::channel::<()>();
    let log = Log::default();
    let inner = Arc::clone(&log);
    rig.engine.attach(Box::new(super::Probe {
        log: Arc::clone(&log),
        f: move |_: AudioBlock<'_, f32>, _: AudioBlockMut<'_, f32>, _: &mut DeviceRtCtx<'_>| {
            entered_tx.send(()).unwrap();
            go_rx.recv().unwrap();
            inner.lock().unwrap().push("processed");
        },
    }));
    let audio = std::thread::spawn(|| HOST.buffer_switch(0));
    entered.recv().unwrap();
    // A second switch meanwhile is skipped, not queued: it must not block.
    HOST.buffer_switch(1);
    let engine = Arc::clone(&rig.engine);
    let stopper = std::thread::spawn(move || engine.detach().unwrap().stopped());
    go.send(()).unwrap();
    audio.join().unwrap();
    stopper.join().unwrap();
    assert_eq!(*log.lock().unwrap(), ["processed", "stopped"]);
}

#[test]
fn b3_one_claim_at_a_time_and_dropping_it_frees_the_host() {
    let _turn = host_turn();
    let [a, b] = ["a", "b"].map(DeviceId::new);
    let claim = HOST.claim(&a).unwrap();
    let e = HOST.claim(&b).err().unwrap();
    assert_eq!(e.kind(), AsioErrorKind::DeviceInUse);
    assert!(HOST.open_caps(&b).is_none());
    // Held, but its driver has not answered yet.
    assert!(HOST.open_caps(&a).unwrap().is_err());
    drop(claim);
    assert!(HOST.open_caps(&a).is_none());
    drop(HOST.claim(&b).unwrap());
}

#[test]
fn b4_queries_are_answered_for_the_messages_the_backend_handles() {
    // Answered with no device open too: drivers ask while they load.
    let supported = |query| HOST.message(Message::IsSupported(query));
    for query in [
        Query::IsSupported,
        Query::EngineVersion,
        Query::ResetRequest,
        Query::BufferSizeChange,
        Query::ResyncRequest,
        Query::LatenciesChanged,
        Query::Overload,
        Query::SupportsTimeInfo,
    ] {
        assert_eq!(supported(Some(query)), 1, "{query:?}");
    }
    assert_eq!(supported(Some(Query::SupportsTimeCode)), 0);
    assert_eq!(supported(None), 0);
    assert_eq!(HOST.message(Message::EngineVersion), 2);
    assert_eq!(HOST.message(Message::SupportsTimeInfo), 1);
    assert_eq!(HOST.message(Message::SupportsTimeCode), 0);
    assert_eq!(HOST.message(Message::Unknown), 0);
}
