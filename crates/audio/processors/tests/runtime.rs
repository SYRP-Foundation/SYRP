// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1: ownership and lifecycle.

use syrp_audio_api::{Precision, ProcessConfig};
use syrp_error::Diagnostic;
use syrp_plugin_api::{
    ParamLayout, ParamRange, ParamSpec, Params, PluginError, PrepareCtx, ProcessIo, Processor,
    RtCtx,
};
use syrp_processors::{ProcessorError, ProcessorRuntime};

/// Counts the calls the runtime makes.
#[derive(Default)]
struct Probe {
    registered: u32,
    prepared: Vec<f64>,
    resets: u32,
    fail_prepare: bool,
    duplicate_id: bool,
}

impl Processor for Probe {
    fn register_params(&mut self, layout: &mut ParamLayout) -> Result<(), PluginError> {
        self.registered += 1;
        let spec = ParamSpec::new("a", "A", ParamRange::new(0.0, 1.0)).with_default(0.25);
        layout.register(spec.clone())?;
        if self.duplicate_id {
            layout.register(spec)?;
        }
        Ok(())
    }

    fn prepare(
        &mut self,
        config: &ProcessConfig,
        cx: &mut PrepareCtx<'_>,
    ) -> Result<(), PluginError> {
        if self.fail_prepare {
            return Err(PluginError::PrepareFailed);
        }
        assert!(cx.param_index("a").is_some());
        self.prepared.push(config.sample_rate());
        Ok(())
    }

    fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {}

    fn reset(&mut self) {
        self.resets += 1;
    }
}

fn config(rate: f64) -> ProcessConfig {
    ProcessConfig::new(rate, 64).unwrap()
}

#[test]
fn b1_new_registers_once_and_starts_released() {
    let runtime = ProcessorRuntime::new(Probe::default()).unwrap();
    assert_eq!(runtime.processor().registered, 1);
    assert!(!runtime.is_prepared());
    assert_eq!(
        (runtime.config(), runtime.param_change_capacity()),
        (None, 0)
    );
    assert_eq!(runtime.layout(), &runtime.processor().default_layout());
    let a = runtime.param_layout().index_of("a").unwrap();
    assert_eq!(runtime.params().get(a), 0.25);
}

#[test]
fn b1_prepare_again_reprepares_without_reset() {
    let mut runtime = ProcessorRuntime::new(Probe::default()).unwrap();
    runtime.prepare(&config(44_100.0)).unwrap();
    runtime.prepare(&config(96_000.0)).unwrap();
    assert!(runtime.is_prepared());
    assert_eq!(runtime.config(), Some(config(96_000.0)));
    assert_eq!(runtime.param_change_capacity(), 8);
    assert_eq!(runtime.processor().prepared, [44_100.0, 96_000.0]);
    assert_eq!(
        (runtime.processor().resets, runtime.processor().registered),
        (0, 1)
    );
}

#[test]
fn b1_release_resets_once_and_allows_prepare_again() {
    let mut runtime = ProcessorRuntime::new(Probe::default()).unwrap();
    runtime.release();
    assert_eq!(runtime.processor().resets, 0, "nothing to release yet");
    runtime.prepare(&config(48_000.0)).unwrap();
    runtime.release();
    runtime.release();
    assert_eq!(runtime.processor().resets, 1);
    assert!(!runtime.is_prepared());
    runtime.prepare(&config(48_000.0)).unwrap();
    assert!(runtime.is_prepared());
}

#[test]
fn b1_failed_prepare_leaves_the_runtime_released() {
    let mut runtime = ProcessorRuntime::new(Probe::default()).unwrap();
    runtime.prepare(&config(48_000.0)).unwrap();
    runtime.processor_mut().fail_prepare = true;
    let error = runtime.prepare(&config(48_000.0)).unwrap_err();
    assert_eq!(error, ProcessorError::Plugin(PluginError::PrepareFailed));
    assert_eq!(error.code().as_str(), "SYRP-PLUGIN-0006");
    assert!(!runtime.is_prepared());
}

#[test]
fn b1_contract_errors_are_wrapped_with_their_own_code() {
    let probe = Probe {
        duplicate_id: true,
        ..Probe::default()
    };
    let error = ProcessorRuntime::new(probe).unwrap_err();
    assert_eq!(error.code(), PluginError::DuplicateParamId.code());
    assert_eq!(error.to_string(), PluginError::DuplicateParamId.to_string());

    let mut runtime = ProcessorRuntime::new(Probe::default()).unwrap();
    let double = config(48_000.0).with_precision(Precision::Double);
    let error = runtime.prepare(&double).unwrap_err();
    assert_eq!(error, PluginError::PrecisionUnsupported.into());
}

#[test]
fn b1_trait_objects_run_and_move_between_threads() {
    let boxed: Box<dyn Processor> = Box::new(Probe::default());
    let mut runtime: ProcessorRuntime<dyn Processor> = ProcessorRuntime::from_box(boxed).unwrap();
    let handles = runtime.handles();
    let a = handles.index_of("a").unwrap();
    let mut runtime = std::thread::spawn(move || {
        runtime.prepare(&config(48_000.0)).unwrap();
        runtime
    })
    .join()
    .unwrap();
    handles.set(a, 0.75);
    assert_eq!(runtime.params().get(a), 0.75, "handles share the values");
    runtime.release();
    assert!(!runtime.is_prepared());
}

#[test]
fn b1_every_error_code_is_catalogued() {
    let catalogue = include_str!("../../../../errors/processor.toml");
    for error in [
        ProcessorError::LayoutWhilePrepared,
        ProcessorError::LayoutRejected,
    ] {
        let line = format!("code = \"{}\"", error.code().as_str());
        assert!(catalogue.lines().any(|l| l == line), "{line}");
    }
}
