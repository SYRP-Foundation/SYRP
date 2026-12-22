//! The crate's error type.

use std::fmt;

use syrp_error::{Diagnostic, ErrorCode};

use crate::ElementId;

/// What can go wrong in the accessibility model. Every variant carries a code from
/// `errors/access.toml`.
///
/// ```
/// use syrp_a11y::{A11yError, ElementId};
/// use syrp_error::Diagnostic;
/// let e = A11yError::DuplicateElement(ElementId::from(7));
/// assert_eq!(e.code().as_str(), "SYRP-ACCESS-0050");
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum A11yError {
    /// The same id appears twice in one element tree (`SYRP-ACCESS-0050`).
    DuplicateElement(ElementId),
    /// An update cannot be applied to the tree; the message says why (`SYRP-ACCESS-0051`).
    InvalidUpdate(&'static str),
}

impl fmt::Display for A11yError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateElement(id) => {
                write!(f, "accessible element {} is in the tree twice", id.get())
            }
            Self::InvalidUpdate(why) => write!(f, "accessibility update does not fit: {why}"),
        }
    }
}

impl std::error::Error for A11yError {}

impl Diagnostic for A11yError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::DuplicateElement(_) => "SYRP-ACCESS-0050",
            Self::InvalidUpdate(_) => "SYRP-ACCESS-0051",
        })
    }
}
