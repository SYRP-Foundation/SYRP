//! [`StateError`] and its `SYRP-STATE-*` codes (catalogued in `errors/state.toml`).

use std::fmt;

use syrp_error::{Diagnostic, ErrorCode};
use syrp_io::IoError;

/// What went wrong in a [`Store`](crate::Store) call. Each kind has its own catalogued code.
///
/// ```
/// use syrp_state::{NodeKey, StateErrorKind, Store};
/// let err = Store::new().upgrade(NodeKey::default()).unwrap_err();
/// assert!(matches!(err.kind(), StateErrorKind::DeadKey));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum StateErrorKind {
    /// `SYRP-STATE-0001`: the child passed to `add_child` already has a parent.
    ChildHasParent,
    /// `SYRP-STATE-0002`: `add_child` would put a node under itself or its own descendant.
    WouldCreateCycle,
    /// `SYRP-STATE-0003`: a `NodeRef` from another store was passed in.
    ForeignNode,
    /// `SYRP-STATE-0004`: `upgrade` was given the key of a freed node.
    DeadKey,
    /// `SYRP-STATE-0005`: `remove_child` was given a node that is not a child of the parent.
    NotAChild,
    /// `SYRP-STATE-0006`: `move_child` was given a source index past the last child.
    IndexOutOfRange,
    /// `SYRP-STATE-0007`: an `UndoManager` bound to one store was used with another.
    ForeignUndoManager,
    /// `SYRP-STATE-0008`: invalid XML tag or attribute name.
    InvalidXmlName,
    /// `SYRP-STATE-0009`: XML cannot represent an array, object or binary property.
    UnsupportedXmlValue,
    /// `SYRP-STATE-0010`: invalid state tree in JSON.
    InvalidJsonTree,
    /// `SYRP-STATE-0011`: JSON cannot represent a binary property.
    BinaryJsonValue,
    /// `SYRP-STATE-0012`: JSON properties exceed the nesting limit or contain a cycle.
    JsonTooDeep,
    /// `SYRP-STATE-0013`: corrupt or truncated binary state.
    InvalidBinary,
    /// `SYRP-STATE-0014`: unknown version of the binary state format.
    UnsupportedBinaryVersion,
    /// `SYRP-STATE-0015`: binary state exceeds the read limits.
    ReadLimitExceeded,
    /// `SYRP-STATE-0016`: a property value nests too deeply or contains itself.
    ValueTooDeep,
    /// `SYRP-STATE-0017`: not enough memory to read binary state.
    OutOfMemory,
    /// `SYRP-STATE-0018`: the binary format cannot represent this kind of value.
    UnsupportedBinaryValue,
    /// `SYRP-STATE-0019`: a change message that is corrupt or cut short.
    InvalidMessage,
    /// `SYRP-STATE-0020`: a change message of an unknown version or kind.
    UnsupportedMessage,
    /// `SYRP-STATE-0021`: a change message names a node or child index the copy does not have.
    MessagePathNotFound,
    /// `SYRP-STATE-0022`: a full sync is for a root of another type.
    RootTypeMismatch,
    /// `SYRP-STATE-0023`: stored properties that are corrupt or not Syrp's.
    InvalidProperties,
    /// `SYRP-STATE-0024`: settings file options without a usable application name.
    MissingApplicationName,
    /// `SYRP-STATE-0025`: settings file options without a library sub-folder, on macOS.
    MissingLibrarySubFolder,
    /// `SYRP-STATE-0026`: the platform gives no folder for settings.
    NoSettingsFolder,
    /// `SYRP-STATE-0027`: application settings were asked for before their options were set.
    NoStorageParameters,
    /// `SYRP-STATE-0028`: the data holds JUCE's invalid `ValueTree`, which has no node.
    NoJuceTree,
    /// `SYRP-STATE-0029`: JUCE's layout cannot represent a name or value.
    UnsupportedJuceValue,
    /// `SYRP-STATE-0030`: XML that JUCE does not write for a `ValueTree`.
    InvalidJuceXml,
}

impl StateErrorKind {
    /// The catalogued code for this kind.
    ///
    /// ```
    /// use syrp_state::StateErrorKind;
    /// assert_eq!(StateErrorKind::DeadKey.code().as_str(), "SYRP-STATE-0004");
    /// ```
    #[must_use]
    pub const fn code(self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::ChildHasParent => "SYRP-STATE-0001",
            Self::WouldCreateCycle => "SYRP-STATE-0002",
            Self::ForeignNode => "SYRP-STATE-0003",
            Self::DeadKey => "SYRP-STATE-0004",
            Self::NotAChild => "SYRP-STATE-0005",
            Self::IndexOutOfRange => "SYRP-STATE-0006",
            Self::ForeignUndoManager => "SYRP-STATE-0007",
            Self::InvalidXmlName => "SYRP-STATE-0008",
            Self::UnsupportedXmlValue => "SYRP-STATE-0009",
            Self::InvalidJsonTree => "SYRP-STATE-0010",
            Self::BinaryJsonValue => "SYRP-STATE-0011",
            Self::JsonTooDeep => "SYRP-STATE-0012",
            Self::InvalidBinary => "SYRP-STATE-0013",
            Self::UnsupportedBinaryVersion => "SYRP-STATE-0014",
            Self::ReadLimitExceeded => "SYRP-STATE-0015",
            Self::ValueTooDeep => "SYRP-STATE-0016",
            Self::OutOfMemory => "SYRP-STATE-0017",
            Self::UnsupportedBinaryValue => "SYRP-STATE-0018",
            Self::InvalidMessage => "SYRP-STATE-0019",
            Self::UnsupportedMessage => "SYRP-STATE-0020",
            Self::MessagePathNotFound => "SYRP-STATE-0021",
            Self::RootTypeMismatch => "SYRP-STATE-0022",
            Self::InvalidProperties => "SYRP-STATE-0023",
            Self::MissingApplicationName => "SYRP-STATE-0024",
            Self::MissingLibrarySubFolder => "SYRP-STATE-0025",
            Self::NoSettingsFolder => "SYRP-STATE-0026",
            Self::NoStorageParameters => "SYRP-STATE-0027",
            Self::NoJuceTree => "SYRP-STATE-0028",
            Self::UnsupportedJuceValue => "SYRP-STATE-0029",
            Self::InvalidJuceXml => "SYRP-STATE-0030",
        })
    }

    fn message(self) -> &'static str {
        match self {
            Self::ChildHasParent => "the child already has a parent",
            Self::WouldCreateCycle => "adding the child would make a node its own ancestor",
            Self::ForeignNode => "the node belongs to another store",
            Self::DeadKey => "the node key refers to a freed node",
            Self::NotAChild => "the node is not a child of this parent",
            Self::IndexOutOfRange => "the child index is out of range",
            Self::ForeignUndoManager => "the undo manager belongs to another store",
            Self::InvalidXmlName => "invalid XML tag or attribute name",
            Self::UnsupportedXmlValue => "XML cannot represent an array, object or binary property",
            Self::InvalidJsonTree => "invalid state tree in JSON",
            Self::BinaryJsonValue => "JSON cannot represent a binary property",
            Self::JsonTooDeep => "JSON properties exceed the nesting limit or contain a cycle",
            Self::InvalidBinary => "corrupt or truncated binary state",
            Self::UnsupportedBinaryVersion => "unknown version of the binary state format",
            Self::ReadLimitExceeded => "binary state exceeds the read limits",
            Self::ValueTooDeep => "a property value nests too deeply or contains itself",
            Self::OutOfMemory => "not enough memory to read binary state",
            Self::UnsupportedBinaryValue => "the binary format cannot represent this kind of value",
            Self::InvalidMessage => "corrupt or truncated change message",
            Self::UnsupportedMessage => "unknown version or kind of change message",
            Self::MessagePathNotFound => {
                "the change message names a node or index that does not exist"
            }
            Self::RootTypeMismatch => "the full sync is for a root node of another type",
            Self::InvalidProperties => "corrupt or unknown stored properties",
            Self::MissingApplicationName => "the settings file options have no application name",
            Self::MissingLibrarySubFolder => "the settings file options have no library sub-folder",
            Self::NoSettingsFolder => "the platform gives no folder for settings",
            Self::NoStorageParameters => "the application settings have no storage parameters",
            Self::NoJuceTree => "the data holds an invalid JUCE ValueTree, so there is no node",
            Self::UnsupportedJuceValue => "JUCE's layout cannot represent this name or value",
            Self::InvalidJuceXml => "the XML is not as JUCE writes a ValueTree",
        }
    }
}

/// An error from a [`Store`](crate::Store) call. The store is unchanged after any error.
///
/// ```
/// use syrp_state::{Diagnostic, NodeKey, Store};
/// let err = Store::new().upgrade(NodeKey::default()).unwrap_err();
/// assert_eq!(err.code().as_str(), "SYRP-STATE-0004");
/// assert!(err.to_string().starts_with("SYRP-STATE-0004: "));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StateError {
    kind: StateErrorKind,
}

impl StateError {
    pub(crate) const fn new(kind: StateErrorKind) -> Self {
        Self { kind }
    }

    /// What went wrong.
    ///
    /// ```
    /// use syrp_state::{StateErrorKind, Store};
    /// let store = Store::new();
    /// let err = store.upgrade(syrp_state::NodeKey::default()).unwrap_err();
    /// assert_eq!(err.kind(), StateErrorKind::DeadKey);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> StateErrorKind {
        self.kind
    }
}

impl fmt::Display for StateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind.code(), self.kind.message())
    }
}

impl std::error::Error for StateError {}

impl Diagnostic for StateError {
    fn code(&self) -> ErrorCode {
        self.kind.code()
    }
}

/// An error from [`persist::write_to`](crate::persist::write_to) or
/// [`persist::read_from`](crate::persist::read_from): either the state or the stream failed.
/// The code, message and source are those of the error inside.
///
/// ```
/// use syrp_state::{Diagnostic, Store, StreamError, persist};
/// syrp_loop_api::ManualLoop::new().with_token(|mt| {
///     let mut empty = syrp_io::MemoryInputStream::new(&[]);
///     let limits = persist::ReadLimits::new();
///     let err = persist::read_from(&Store::new(), mt, &mut empty, limits).unwrap_err();
///     assert!(matches!(err, StreamError::State(_)));
///     assert_eq!(err.code().as_str(), "SYRP-STATE-0013");
/// });
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub enum StreamError {
    /// The tree cannot be written, or the bytes read are not a valid tree.
    State(StateError),
    /// The stream failed.
    Io(IoError),
}

impl From<StateError> for StreamError {
    fn from(error: StateError) -> Self {
        Self::State(error)
    }
}

impl From<IoError> for StreamError {
    fn from(error: IoError) -> Self {
        Self::Io(error)
    }
}

impl fmt::Display for StreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::State(error) => error.fmt(f),
            Self::Io(error) => write!(f, "{}: {error}", error.code()),
        }
    }
}

impl std::error::Error for StreamError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::State(error) => error.source(),
            Self::Io(error) => error.source(),
        }
    }
}

impl Diagnostic for StreamError {
    fn code(&self) -> ErrorCode {
        match self {
            Self::State(error) => error.code(),
            Self::Io(error) => error.code(),
        }
    }
}
