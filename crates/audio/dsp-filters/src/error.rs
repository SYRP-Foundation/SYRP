// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`FilterError`], catalogued in `errors/dsp.toml`.

use std::fmt;

use syrp_error::{Diagnostic, ErrorCode};

/// What can go wrong when a filter is designed. Each variant carries a code from
/// `errors/dsp.toml`. It is `Copy`, so a failed design on the audio thread frees nothing.
///
/// ```
/// use syrp_dsp_filters::{FilterError, IirCoefficients};
/// use syrp_error::Diagnostic;
/// let err = IirCoefficients::<f32>::make_first_order_low_pass(48_000.0, 24_000.0).unwrap_err();
/// assert!(matches!(err, FilterError::FrequencyOutOfRange { .. }));
/// assert_eq!(err.code().as_str(), "SYRP-DSP-0005");
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum FilterError {
    /// A design frequency is not strictly between 0 and half the sample rate, or the sample
    /// rate is not finite and positive (`SYRP-DSP-0005`).
    #[non_exhaustive]
    FrequencyOutOfRange {
        /// The requested frequency in Hz.
        frequency: f64,
        /// The sample rate in Hz.
        sample_rate: f64,
    },
    /// A design parameter is outside the range its documentation gives, or not a number
    /// (`SYRP-DSP-0006`).
    #[non_exhaustive]
    InvalidParameter {
        /// Which parameter.
        name: &'static str,
        /// Its value.
        value: f64,
    },
    /// Raw coefficients do not describe a filter this crate can run: an empty side, an order
    /// above [`IirCoefficients::MAX_ORDER`](crate::IirCoefficients::MAX_ORDER), a leading
    /// denominator of zero, or a value that is not finite (`SYRP-DSP-0007`).
    #[non_exhaustive]
    InvalidCoefficients {
        /// The number of feed-forward (`b`) coefficients given.
        numerator: usize,
        /// The number of feedback (`a`) coefficients given.
        denominator: usize,
    },
    /// Published coefficients need more filter memory than the running filters reserved
    /// (`SYRP-DSP-0008`).
    #[non_exhaustive]
    StateTooLarge {
        /// The samples per channel the set needs.
        size: usize,
        /// The samples per channel the filters have.
        max: usize,
    },
    /// A buffer for taps or filter memory could not be allocated (`SYRP-DSP-0001`).
    #[non_exhaustive]
    CannotAllocate {
        /// What the buffer is for.
        what: &'static str,
        /// The number of elements requested.
        len: usize,
    },
}

impl fmt::Display for FilterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::FrequencyOutOfRange {
                frequency,
                sample_rate,
            } => write!(
                f,
                "filter frequency {frequency} Hz is not between 0 and half of the sample rate {sample_rate} Hz"
            ),
            Self::InvalidParameter { name, value } => {
                write!(f, "filter {name} {value} is outside its valid range")
            }
            Self::InvalidCoefficients {
                numerator,
                denominator,
            } => write!(
                f,
                "{numerator} numerator and {denominator} denominator coefficients do not form a usable filter"
            ),
            Self::StateTooLarge { size, max } => write!(
                f,
                "the coefficients need {size} samples of state per channel, but the running filters reserved {max}"
            ),
            Self::CannotAllocate { what, len } => {
                write!(f, "cannot allocate {what} of {len} elements")
            }
        }
    }
}

impl std::error::Error for FilterError {}

impl Diagnostic for FilterError {
    fn code(&self) -> ErrorCode {
        match self {
            Self::FrequencyOutOfRange { .. } => ErrorCode::new("SYRP-DSP-0005"),
            Self::InvalidParameter { .. } => ErrorCode::new("SYRP-DSP-0006"),
            Self::InvalidCoefficients { .. } => ErrorCode::new("SYRP-DSP-0007"),
            Self::StateTooLarge { .. } => ErrorCode::new("SYRP-DSP-0008"),
            Self::CannotAllocate { .. } => ErrorCode::new("SYRP-DSP-0001"),
        }
    }
}

/// `value` if it is finite and positive.
pub(crate) fn positive(name: &'static str, value: f64) -> Result<f64, FilterError> {
    if value.is_finite() && value > 0.0 {
        Ok(value)
    } else {
        Err(FilterError::InvalidParameter { name, value })
    }
}

/// An empty vector with room for exactly `len` elements, or `CannotAllocate`.
pub(crate) fn vec_with_capacity<T>(what: &'static str, len: usize) -> Result<Vec<T>, FilterError> {
    let mut v = Vec::new();
    v.try_reserve_exact(len)
        .map_err(|_| FilterError::CannotAllocate { what, len })?;
    Ok(v)
}
