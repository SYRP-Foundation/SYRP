// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ParamTreeError`], catalogued in `errors/processor.toml`.

use std::fmt;

use syrp_error::{Diagnostic, ErrorCode};
use syrp_state::StateError;

use crate::ProcessorError;

/// Why a [`ParamTree`](crate::ParamTree) could not be made or changed. Whatever was asked for
/// has then not happened at all.
/// ```
/// use syrp_error::Diagnostic;
/// use syrp_processors::ParamTreeError;
/// let error = ParamTreeError::UnknownParam("gian".into());
/// assert_eq!(error.code().as_str(), "SYRP-PROCESSOR-0200");
/// assert_eq!(error.to_string(), "the processor has no parameter with the id \"gian\"");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ParamTreeError {
    /// The processor has no parameter with this id (`SYRP-PROCESSOR-0200`).
    UnknownParam(String),
    /// The processor has a parameter with this id, but the tree's layout does not
    /// (`SYRP-PROCESSOR-0201`).
    MissingParam(String),
    /// The tree's layout describes the parameter with this id in another way than the processor
    /// does (`SYRP-PROCESSOR-0202`).
    ParamMismatch(String),
    /// The tree's layout has this id twice among its parameters or among its groups, or a group
    /// with an empty id (`SYRP-PROCESSOR-0203`).
    InvalidId(String),
    /// A state tree has a root of another type than the parameter tree, a parameter without an
    /// id, or a parameter with this id twice or without a number (`SYRP-PROCESSOR-0204`).
    MalformedState(String),
    /// The tree was made for another runtime (`SYRP-PROCESSOR-0205`).
    ForeignRuntime,
    /// The runtime could not save or load its state. The error keeps its own code.
    Runtime(ProcessorError),
    /// The state store refused the call, for example because the undo manager belongs to
    /// another store. The error keeps its own code.
    State(StateError),
}

impl fmt::Display for ParamTreeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownParam(id) => {
                write!(f, "the processor has no parameter with the id {id:?}")
            }
            Self::MissingParam(id) => {
                write!(f, "the layout lacks the processor's parameter {id:?}")
            }
            Self::ParamMismatch(id) => write!(
                f,
                "the layout and the processor differ in the name, range, default or unit of {id:?}"
            ),
            Self::InvalidId(id) => write!(f, "the id {id:?} is empty or used twice in the layout"),
            Self::MalformedState(at) => write!(f, "the state tree is malformed at {at:?}"),
            Self::ForeignRuntime => f.write_str("the parameter tree belongs to another runtime"),
            Self::Runtime(inner) => inner.fmt(f),
            Self::State(inner) => inner.fmt(f),
        }
    }
}

impl std::error::Error for ParamTreeError {}

impl Diagnostic for ParamTreeError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::UnknownParam(_) => "SYRP-PROCESSOR-0200",
            Self::MissingParam(_) => "SYRP-PROCESSOR-0201",
            Self::ParamMismatch(_) => "SYRP-PROCESSOR-0202",
            Self::InvalidId(_) => "SYRP-PROCESSOR-0203",
            Self::MalformedState(_) => "SYRP-PROCESSOR-0204",
            Self::ForeignRuntime => "SYRP-PROCESSOR-0205",
            Self::Runtime(inner) => return inner.code(),
            Self::State(inner) => return inner.code(),
        })
    }
}

impl From<StateError> for ParamTreeError {
    fn from(error: StateError) -> Self {
        Self::State(error)
    }
}

impl From<ProcessorError> for ParamTreeError {
    fn from(error: ProcessorError) -> Self {
        Self::Runtime(error)
    }
}
