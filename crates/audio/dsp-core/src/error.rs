// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`DspError`], catalogued in `errors/dsp.toml`.

use std::fmt;

use syrp_error::{Diagnostic, ErrorCode};

/// The error type of this crate. Each variant carries a code from `errors/dsp.toml`.
///
/// ```
/// use syrp_audio_api::ProcessConfig;
/// use syrp_dsp_core::{DspError, DspProcessor, DspSpec, LaneProcessor, ProcessorDuplicator};
/// use syrp_error::Diagnostic;
/// # struct Nop; impl LaneProcessor<()> for Nop { type Lanes = syrp_simd::F32x8; fn prepare(&mut self, _: &DspSpec, _: &()) -> Result<(), DspError> { Ok(()) } fn reset(&mut self) {} fn process_lanes(&mut self, _: &(), _: &mut [syrp_simd::F32x8], _: bool) {} }
/// let mut dup = ProcessorDuplicator::new((), || Nop);
/// let err = dup.prepare(&DspSpec::new(ProcessConfig::new(48_000.0, usize::MAX)?, 1)).unwrap_err();
/// assert!(matches!(err, DspError::CannotAllocate { .. }));
/// assert_eq!(err.code().as_str(), "SYRP-DSP-0001");
/// assert!(err.to_string().contains("scratch"));
/// # Ok::<(), syrp_audio_api::AudioError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DspError {
    /// A buffer sized from the spec could not be allocated (`SYRP-DSP-0001`).
    #[non_exhaustive]
    CannotAllocate {
        /// What the buffer is for.
        what: &'static str,
        /// The number of elements requested.
        len: usize,
    },
    /// [`Fft::new`](crate::Fft::new) was asked for an order above
    /// [`Fft::MAX_ORDER`](crate::Fft::MAX_ORDER) (`SYRP-DSP-0002`).
    #[non_exhaustive]
    OrderTooLarge {
        /// The requested order.
        order: u32,
        /// The largest supported order.
        max: u32,
    },
    /// A lookup table was asked for fewer than two points, or a transform for an input
    /// range that is not finite with `min < max` (`SYRP-DSP-0003`).
    #[non_exhaustive]
    InvalidTable {
        /// The requested number of points.
        num_points: usize,
    },
    /// A [`Matrix`](crate::Matrix) builder got data of the wrong length for the shape
    /// (`SYRP-DSP-0004`).
    MatrixShape,
}

impl DspError {
    /// A failed allocation (`SYRP-DSP-0001`), for processors outside this crate that
    /// allocate in [`DspProcessor::prepare`](crate::DspProcessor::prepare).
    ///
    /// The variant is `#[non_exhaustive]`, so other crates build it with this constructor.
    ///
    /// ```
    /// use syrp_dsp_core::DspError;
    /// use syrp_error::Diagnostic;
    ///
    /// let err = DspError::cannot_allocate("filter state", 1 << 40);
    /// assert!(matches!(err, DspError::CannotAllocate { what: "filter state", .. }));
    /// assert_eq!(err.code().as_str(), "SYRP-DSP-0001");
    /// ```
    #[must_use]
    pub const fn cannot_allocate(what: &'static str, len: usize) -> Self {
        Self::CannotAllocate { what, len }
    }
}

impl fmt::Display for DspError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::CannotAllocate { what, len } => {
                write!(f, "cannot allocate the {what} ({len} elements)")
            }
            Self::OrderTooLarge { order, max } => {
                write!(
                    f,
                    "FFT order {order} is above the largest supported order {max}"
                )
            }
            Self::InvalidTable { num_points } => write!(
                f,
                "a lookup table needs at least 2 points and a finite range with min < max \
                 (got {num_points} points)"
            ),
            Self::MatrixShape => write!(f, "the data does not fit the requested matrix shape"),
        }
    }
}

impl std::error::Error for DspError {}

impl Diagnostic for DspError {
    fn code(&self) -> ErrorCode {
        match self {
            Self::CannotAllocate { .. } => ErrorCode::new("SYRP-DSP-0001"),
            Self::OrderTooLarge { .. } => ErrorCode::new("SYRP-DSP-0002"),
            Self::InvalidTable { .. } => ErrorCode::new("SYRP-DSP-0003"),
            Self::MatrixShape => ErrorCode::new("SYRP-DSP-0004"),
        }
    }
}

/// An empty vector with room for exactly `len` elements, or `CannotAllocate`.
pub(crate) fn vec_with_capacity<T>(what: &'static str, len: usize) -> Result<Vec<T>, DspError> {
    let mut v = Vec::new();
    v.try_reserve_exact(len)
        .map_err(|_| DspError::CannotAllocate { what, len })?;
    Ok(v)
}
