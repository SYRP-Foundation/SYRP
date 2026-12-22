// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The crate's error type. Its codes, `SYRP-THREAD-0100` to `0149`, are in `errors/thread.toml`.

use std::borrow::Cow;
use std::fmt;

use syrp_error::{Diagnostic, ErrorCode};

/// Everything that can fail in this crate. Each variant has a stable code.
///
/// Refused real-time scheduling is not an error: see
/// [`SchedulingGrant::Refused`](crate::SchedulingGrant::Refused).
///
/// ```
/// use syrp_audio_workgroup::{Diagnostic, RealtimeRequest};
/// let err = RealtimeRequest::for_audio(0.0, 128).unwrap_err();
/// assert_eq!(err.code().as_str(), "SYRP-THREAD-0103");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkgroupError {
    /// SYRP-THREAD-0100: the calling thread already belongs to a workgroup, this one or
    /// another. Its existing membership is unchanged.
    AlreadyJoined,
    /// SYRP-THREAD-0101: the workgroup was cancelled by its owner and takes no new threads.
    Cancelled,
    /// SYRP-THREAD-0102: the OS refused the join for another reason.
    #[non_exhaustive]
    JoinFailed {
        /// The error number the OS returned.
        os_error: i32,
    },
    /// SYRP-THREAD-0103: a [`RealtimeRequest`](crate::RealtimeRequest) is inconsistent.
    #[non_exhaustive]
    InvalidRequest {
        /// Which rule the request broke.
        reason: &'static str,
    },
    /// SYRP-THREAD-0104: the OS could not create a worker thread.
    #[non_exhaustive]
    SpawnFailed {
        /// The OS error code, when the OS reported one.
        os_error: Option<i32>,
    },
}

impl Diagnostic for WorkgroupError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::AlreadyJoined => "SYRP-THREAD-0100",
            Self::Cancelled => "SYRP-THREAD-0101",
            Self::JoinFailed { .. } => "SYRP-THREAD-0102",
            Self::InvalidRequest { .. } => "SYRP-THREAD-0103",
            Self::SpawnFailed { .. } => "SYRP-THREAD-0104",
        })
    }

    fn hint(&self) -> Option<Cow<'static, str>> {
        Some(match self {
            Self::AlreadyJoined => "drop the thread's current token before joining".into(),
            Self::Cancelled => "fetch the current workgroup from the device or host".into(),
            Self::JoinFailed { .. } => {
                "run without the workgroup; the thread's scheduling is unaffected".into()
            }
            Self::InvalidRequest { .. } => {
                "keep the period and work time non-zero, with the work inside the period".into()
            }
            Self::SpawnFailed { .. } => "start fewer threads".into(),
        })
    }
}

impl fmt::Display for WorkgroupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: ", self.code())?;
        match self {
            Self::AlreadyJoined => f.write_str("the thread already belongs to a workgroup"),
            Self::Cancelled => f.write_str("the workgroup was cancelled"),
            Self::JoinFailed { os_error } => {
                write!(f, "the OS refused the workgroup join (OS error {os_error})")
            }
            Self::InvalidRequest { reason } => write!(f, "invalid real-time request: {reason}"),
            Self::SpawnFailed { os_error } => {
                f.write_str("the OS could not create the worker thread")?;
                os_error.map_or(Ok(()), |code| write!(f, " (OS error {code})"))
            }
        }
    }
}

impl std::error::Error for WorkgroupError {}
