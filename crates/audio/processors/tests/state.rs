// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B7: saving and loading state.

use proptest::prelude::*;
use syrp_audio_api::ProcessConfig;
use syrp_plugin_api::{
    ParamLayout, ParamRange, Params, PluginError, PluginState, PrepareCtx, ProcessIo, Processor,
    RtCtx, StateEnvelope,
};
use syrp_processors::{FloatParam, IntParam, ProcessorError, ProcessorRuntime};

/// Registers the parameters named in `ids` ("n" is an integer from 0 to 9, the others floats
/// from 0 to 1) and keeps three bytes of its own.
struct Plugin {
    ids: &'static [&'static str],
    own: [u8; 3],
}

impl Processor for Plugin {
    fn register_params(&mut self, layout: &mut ParamLayout) -> Result<(), PluginError> {
        for &id in self.ids {
            if id == "n" {
                IntParam::new(id, id, 0..=9)
                    .with_default(3)
                    .register(layout)?;
            } else {
                let unit = ParamRange::new(0.0, 1.0);
                FloatParam::new(id, id, unit)
                    .with_default(0.5)
                    .register(layout)?;
            }
        }
        Ok(())
    }

    fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> {
        Ok(())
    }

    fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {}
}

impl PluginState for Plugin {
    fn state_version(&self) -> u32 {
        2
    }

    fn save_state(&self, out: &mut Vec<u8>) -> Result<(), PluginError> {
        out.extend_from_slice(&self.own);
        Ok(())
    }

    fn load_state(&mut self, _: u32, data: &[u8]) -> Result<(), PluginError> {
        self.own = data.try_into().map_err(|_| PluginError::StateMalformed)?;
        Ok(())
    }
}

fn runtime(ids: &'static [&'static str], own: [u8; 3]) -> ProcessorRuntime<Plugin> {
    ProcessorRuntime::with_state(Plugin { ids, own }).unwrap()
}

fn set(runtime: &ProcessorRuntime<Plugin>, id: &str, value: f64) {
    let handles = runtime.handles();
    handles.set(handles.index_of(id).unwrap(), value);
}

fn get(runtime: &ProcessorRuntime<Plugin>, id: &str) -> f32 {
    runtime
        .params()
        .get(runtime.param_layout().index_of(id).unwrap())
}

const GOLDEN: &[u8] = b"SYST\x01\x00\x00\x00\x01\x00\x00\x00\x39\x00\x00\x00\x00\x00\x00\x00\
    \x02\x00\x00\x00\
    \x04\x00\x00\x00gain\x00\x00\x00\x3f\
    \x01\x00\x00\x00n\x00\x00\x40\x40\
    \x01\x17\x00\x00\x00\x00\x00\x00\x00\
    SYST\x01\x00\x00\x00\x02\x00\x00\x00\x03\x00\x00\x00\x00\x00\x00\x00\x07\x08\x09";

#[test]
fn b7_payload_layout_is_pinned() {
    let mut rt = runtime(&["gain", "n"], [7, 8, 9]);
    assert_eq!(rt.save_state().unwrap(), GOLDEN);
    set(&rt, "gain", 0.0);
    rt.processor_mut().own = [0; 3];
    rt.load_state(GOLDEN).unwrap();
    assert_eq!((get(&rt, "gain"), rt.processor().own), (0.5, [7, 8, 9]));
}

#[test]
fn b7_values_are_matched_by_id_and_unknown_ids_ignored() {
    let old = runtime(&["gone", "gain", "n"], [1; 3]);
    set(&old, "gain", 0.25);
    set(&old, "n", 8.0);
    let mut new = runtime(&["n", "gain"], [0; 3]);
    new.load_state(&old.save_state().unwrap()).unwrap();
    assert_eq!((get(&new, "gain"), get(&new, "n")), (0.25, 8.0));
}

#[test]
fn b7_missing_ids_keep_their_value_syrp_choice() {
    let mut new = runtime(&["gain", "added"], [0; 3]);
    set(&new, "added", 0.75);
    new.load_state(&runtime(&["gain"], [1; 3]).save_state().unwrap())
        .unwrap();
    assert_eq!(get(&new, "added"), 0.75, "not reset to the default of 0.5");
}

#[test]
fn b7_own_state_is_optional_on_both_sides() {
    let ids = &["gain"];
    let mut plain = ProcessorRuntime::new(Plugin { ids, own: [5; 3] }).unwrap();
    let mut stateful = runtime(ids, [6; 3]);
    set(&stateful, "gain", 0.125);
    plain.load_state(&stateful.save_state().unwrap()).unwrap();
    assert_eq!(
        (get(&plain, "gain"), plain.processor().own),
        (0.125, [5; 3])
    );
    set(&plain, "gain", 1.0);
    stateful.load_state(&plain.save_state().unwrap()).unwrap();
    assert_eq!(
        (get(&stateful, "gain"), stateful.processor().own),
        (1.0, [6; 3])
    );
}

/// A version 1 blob with the given payload.
fn blob(payload: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    StateEnvelope::write(1, &payload.concat(), &mut out);
    out
}

#[test]
fn b7_values_outside_the_range_are_limited() {
    let mut rt = runtime(&["n", "gain"], [0; 3]);
    let value = |v: f32| v.to_le_bytes();
    let two = blob(&[
        &[2, 0, 0, 0],
        &[&b"\x01\0\0\0n"[..], &value(1e9)].concat(),
        &[&b"\x04\0\0\0gain"[..], &value(-2.0)].concat(),
        &[0],
    ]);
    rt.load_state(&two).unwrap();
    assert_eq!((get(&rt, "n"), get(&rt, "gain")), (9.0, 0.0));
    // Saving limits them too, so that what it writes can always be loaded.
    let n = rt.param_layout().index_of("n").unwrap();
    rt.params().set(n, f32::NAN);
    let saved = rt.save_state().unwrap();
    rt.load_state(&saved).unwrap();
    assert_eq!(get(&rt, "n"), 0.0);
}

#[test]
fn b7_corrupt_blobs_change_nothing() {
    let mut rt = runtime(&["gain", "n"], [4; 3]);
    let mut refused = |blob: &[u8], error: PluginError| {
        set(&rt, "gain", 0.875);
        assert_eq!(
            rt.load_state(blob),
            Err(ProcessorError::Plugin(error)),
            "{blob:?}"
        );
        assert_eq!(
            (get(&rt, "gain"), get(&rt, "n"), rt.processor().own),
            (0.875, 3.0, [4; 3])
        );
    };
    use PluginError::{StateMalformed, StateTooNew};
    for end in 0..GOLDEN.len() {
        refused(&GOLDEN[..end], StateMalformed);
        if end >= 20 {
            // The same cut with an envelope that fits it.
            refused(&blob(&[&GOLDEN[20..end]]), StateMalformed);
        }
    }
    refused(&[GOLDEN, &[0]].concat(), StateMalformed);
    refused(&blob(&[&GOLDEN[20..], &[0]]), StateMalformed);

    let n = b"\x01\0\0\0n\0\0\0\0";
    let nan = [&n[..5], &f32::NAN.to_le_bytes()].concat();
    refused(&blob(&[&[2, 0, 0, 0], n, n, &[0]]), StateMalformed);
    refused(&blob(&[&[1, 0, 0, 0], &nan, &[0]]), StateMalformed);
    refused(
        &blob(&[&[1, 0, 0, 0], b"\x01\0\0\0\xff\0\0\0\0", &[0]]),
        StateMalformed,
    );
    refused(
        &blob(&[&[1, 0, 0, 0], b"\0\0\0\0\0\0\0\0", &[0]]),
        StateMalformed,
    );
    refused(&blob(&[&[0, 0, 0, 0], &[2]]), StateMalformed);
    refused(&blob(&[&[255; 4], n, &[0]]), StateMalformed);

    let with_version = |at: usize, version: u8| {
        let mut bytes = GOLDEN.to_vec();
        bytes[at] = version;
        bytes
    };
    refused(&with_version(8, 0), StateMalformed);
    refused(&with_version(8, 2), StateTooNew);
    // The processor's own state, at byte 54, is from a later version of the processor.
    assert_eq!(GOLDEN[62], 2);
    refused(&with_version(62, 3), StateTooNew);
}

proptest! {
    #[test]
    fn b7_any_values_round_trip(gain in 0.0..=1.0f32, n in 0..=9i32, own in any::<[u8; 3]>()) {
        let from = runtime(&["gain", "n"], own);
        set(&from, "gain", f64::from(gain));
        set(&from, "n", f64::from(n));
        let mut to = runtime(&["n", "gain"], [0; 3]);
        to.load_state(&from.save_state().unwrap()).unwrap();
        prop_assert_eq!((get(&to, "gain"), get(&to, "n")), (gain, n as f32));
        prop_assert_eq!(to.processor().own, own);
    }

    #[test]
    fn b7_random_bytes_never_panic(at in 0..GOLDEN.len(), byte in any::<u8>()) {
        let mut bytes = GOLDEN.to_vec();
        bytes[at] = byte;
        let _ = runtime(&["gain", "n"], [0; 3]).load_state(&bytes);
    }
}
