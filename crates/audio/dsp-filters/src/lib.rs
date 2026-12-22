// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Syrp DSP filters (master plan §4.9, layer L3): the filters of JUCE's `juce_dsp`, rebuilt
//! from the public DSP literature on `syrp-dsp-core`'s processor model.
//!
//! - IIR: [`IirCoefficients`] and [`ArrayCoefficients`] (the bilinear-transform designs of
//!   R. Bristow-Johnson's *Audio EQ Cookbook*), run by [`IirFilter`].
//! - FIR: [`FirCoefficients`], run by [`FirFilter`].
//! - [`FilterDesign`]: linear-phase FIR and high-order IIR low-passes from specifications.
//! - [`StateVariableTptFilter`] and [`FirstOrderTptFilter`]: topology-preserving filters whose
//!   parameters can move at audio rate, and the older [`StateVariableFilter`].
//! - [`LinkwitzRileyFilter`]: a crossover whose bands sum flat.
//! - [`LadderFilter`]: a saturating four-pole ladder.
//! - [`BallisticsFilter`]: an envelope follower with attack and release.
//! - [`DelayLine`]: a fractional delay with four interpolation types.
//! - [`CoefficientsPublisher`] swaps the coefficients of running filters from another thread
//!   without locking or freeing on the audio thread.
//!
//! Every filter is generic over a [`DspSample`](syrp_dsp_core::DspSample) (ADR 0003 D5):
//! `IirFilter<f32>` filters one channel and `IirFilter<F32x8>` eight at once, with identical
//! results per channel.
//!
//! ```
//! use syrp_audio_api::{AudioBlockMut, ProcessConfig};
//! use syrp_dsp_core::{DspProcessor, DspSpec, ProcessContext};
//! use syrp_dsp_filters::{BUTTERWORTH_Q, IirCoefficients, IirFilter};
//! use syrp_simd::F32x4;
//!
//! // One stereo low-pass: two of the four lanes carry a channel.
//! let coefficients = IirCoefficients::make_low_pass(48_000.0, 1_000.0, BUTTERWORTH_Q)?;
//! let mut filter = IirFilter::<F32x4>::new(coefficients);
//! filter.prepare(&DspSpec::new(ProcessConfig::new(48_000.0, 64)?, 2))?;
//! let mut data = [1.0_f32; 2 * 64];
//! filter.process(&mut ProcessContext::replacing(AudioBlockMut::new(&mut data, 2, 64, 64)?));
//! assert!(data[0] < 0.01 && data[63] > 0.9); // the step response has nearly settled
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod ballistics;
mod delay_line;
mod design;
mod error;
mod fir;
mod iir;
mod ladder;
mod lanes;
mod linkwitz_riley;
mod response;
mod shared;
mod tpt;

pub use ballistics::{BallisticsFilter, BallisticsLevelType};
pub use delay_line::{DelayLine, interpolation};
pub use design::{FilterDesign, PolyphaseAllpass};
pub use error::FilterError;
pub use fir::{FirCoefficients, FirFilter};
pub use iir::{ArrayCoefficients, BUTTERWORTH_Q, IirCoefficients, IirFilter};
pub use ladder::{LadderFilter, LadderFilterMode};
pub use linkwitz_riley::{LinkwitzRileyFilter, LinkwitzRileyFilterType};
pub use shared::{Coefficients, CoefficientsPublisher, CoefficientsSource};
pub use tpt::{
    FirstOrderTptFilter, FirstOrderTptFilterType, StateVariableFilter, StateVariableParameters,
    StateVariableTptFilter, StateVariableTptFilterType,
};
