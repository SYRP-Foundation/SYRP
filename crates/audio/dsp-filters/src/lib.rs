// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Syrp DSP filters (master plan §4.9, layer L3): the filters of JUCE's `juce_dsp`, rebuilt
//! from the public DSP literature on `syrp-dsp-core`'s processor model.
//!
//! - IIR designs: [`IirCoefficients`] and [`ArrayCoefficients`] (the bilinear-transform
//!   designs of R. Bristow-Johnson's *Audio EQ Cookbook*), with their frequency responses.
//!
//! ```
//! use syrp_dsp_filters::{BUTTERWORTH_Q, IirCoefficients};
//! let c = IirCoefficients::<f32>::make_low_pass(48_000.0, 1_000.0, BUTTERWORTH_Q)?;
//! assert!(c.magnitude_for_frequency(100.0, 48_000.0) > 0.99);
//! assert!(c.magnitude_for_frequency(10_000.0, 48_000.0) < 0.01);
//! # Ok::<(), syrp_dsp_filters::FilterError>(())
//! ```

mod error;
mod iir;
mod response;

pub use error::FilterError;
pub use iir::{ArrayCoefficients, BUTTERWORTH_Q, IirCoefficients};
