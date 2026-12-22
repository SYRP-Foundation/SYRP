// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The host-side runtime for Syrp processors.
//!
//! [`ProcessorRuntime`] owns one [`Processor`](syrp_plugin_api::Processor) and drives it the way
//! every host does: register its parameters, agree on a bus layout, prepare, process, release.
//! Plugin wrappers, the processor graph and hosted plugins all go through it, so each of them
//! follows the same rules.
//!
//! [`ProcessorGraph`] joins several processors by audio and MIDI connections into one.
//! [`ParamTree`] mirrors a processor's parameters into a state store, for saving and editors.
//!
//! ```
//! use syrp_audio_api::{AudioBlockMut, ProcessConfig};
//! use syrp_plugin_api::*;
//! use syrp_processors::{EventIo, ProcessorRuntime};
//!
//! struct Silence;
//! impl Processor for Silence {
//!     fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) }
//!     fn process(&mut self, io: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {
//!         if let Some(mut audio) = io.audio_f32() { audio.fill(0.0); }
//!     }
//! }
//!
//! let mut runtime = ProcessorRuntime::new(Silence)?;
//! runtime.prepare(&ProcessConfig::new(48_000.0, 512)?)?;
//!
//! let mut samples = [1.0f32; 2 * 64];
//! let audio = AudioBlockMut::new(&mut samples, 2, 64, 64)?;
//! runtime.process_f32(audio, 2, EventIo::none(), &ParamChanges::new(), None)?;
//! assert_eq!(samples, [0.0; 2 * 64]);
//! runtime.release();
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod attach;
mod bypass;
mod error;
mod graph;
mod layout;
mod notify;
mod param_tree;
mod params;
mod process;
mod runtime;
mod smoothing;
mod state;

pub use attach::ParamAttachment;
pub use bypass::BypassSwitch;
pub use error::ProcessorError;
pub use graph::{
    CompileTicket, Connection, GraphError, GraphEvent, GraphListener, GraphListenerId, GraphNode,
    GraphProcessor, IoKind, IoNode, NewNode, NodeChannel, NodeFactory, NodeId, ProcessorGraph,
    RenderPlan,
};
pub use layout::{BusDirection, BusRef};
pub use notify::{DetailsChange, ListenerId, ProcessorListener, ProcessorNotifier};
pub use param_tree::{
    BoundState, ParamRef, ParamTree, ParamTreeError, ParamTreeGroup, ParamTreeLayout,
};
pub use params::{
    Bool, BoolHandle, BoolParam, Choice, ChoiceHandle, ChoiceParam, Float, FloatHandle, FloatParam,
    Int, IntHandle, IntParam, Param, ParamGroup, ParamGroups, ParamHandle, ParamKind,
};
pub use process::EventIo;
pub use runtime::ProcessorRuntime;
pub use smoothing::ParamSmoothers;
