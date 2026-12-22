// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`MpeError`], catalogued in `errors/mpe.toml`.

use std::fmt;

use syrp_error::{Diagnostic, ErrorCode};

/// Errors from this crate.
/// ```
/// use syrp_error::Diagnostic;
/// let e = syrp_mpe::MpeValue::from_7bit(128).unwrap_err();
/// assert_eq!(e.code().as_str(), "SYRP-MPE-0001");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MpeError {
    /// A channel, note or value outside its range, or a NaN (`SYRP-MPE-0001`).
    ValueOutOfRange,
    /// Too many member channels, a pitch-bend range above 96 semitones, or an inactive zone
    /// where an active one is needed (`SYRP-MPE-0002`).
    InvalidZone,
    /// The instrument already tracks as many notes as it was built for (`SYRP-MPE-0003`).
    NoteTableFull,
    /// The note table could not be allocated (`SYRP-MPE-0004`).
    OutOfMemory,
}

impl fmt::Display for MpeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            MpeError::ValueOutOfRange => "MPE channel, note or value out of range",
            MpeError::InvalidZone => "invalid MPE zone",
            MpeError::NoteTableFull => "MPE note table is full",
            MpeError::OutOfMemory => "out of memory for the MPE note table",
        })
    }
}

impl std::error::Error for MpeError {}

impl Diagnostic for MpeError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            MpeError::ValueOutOfRange => "SYRP-MPE-0001",
            MpeError::InvalidZone => "SYRP-MPE-0002",
            MpeError::NoteTableFull => "SYRP-MPE-0003",
            MpeError::OutOfMemory => "SYRP-MPE-0004",
        })
    }
}
