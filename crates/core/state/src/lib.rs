//! The Syrp state store (master plan §5.9, ADR 0003 D2): the data-oriented core that
//! `syrp-compat-state`'s `ValueTree` is later built over.
//!
//! A [`Store`] is one state document: a slotmap arena of nodes. Each node has a type
//! [`Identifier`](syrp_var::Identifier), properties as a small vector of
//! `(Identifier, Var)` pairs kept sorted by identifier, and an ordered list of children.
//! Nodes are reached through counted [`NodeRef`] handles (shallow clone, identity equality) or
//! uncounted `Copy` [`NodeKey`]s that [`Store::upgrade`] turns back into handles.
//!
//! Store methods and [`persist`] writers take nodes by reference. Mutations also take
//! the [`MessageThread`](syrp_loop_api::MessageThread) token. Misuse returns a coded
//! [`StateError`] and leaves the store unchanged.
//!
//! ## Reference counts and the change log
//! A node's count is its live handles and subscriptions, one for its parent link and one per
//! undelivered [`LogRecord`] naming it. At zero the slot is freed, and each child loses its
//! parent link and that count. A detached subtree lives while held and is reclaimed after. A
//! parent freed while a child is held leaves the child parentless (a Syrp choice).
//!
//! Every mutation appends [`Change`] records, then delivers them to [`Subscription`] listeners
//! once its borrow is released. [`LogCursor`]s read the log; see [`Store::subscribe`] for the
//! delivery rules. [`Store::deep_copy`] and [`Store::is_equivalent`] work on whole subtrees.
//!
//! Each logged mutation has a `*_with_undo` sibling that adds its records to an
//! [`UndoManager`] transaction, for [`UndoManager::undo`] and [`UndoManager::redo`]; work outside
//! the store joins a transaction as an [`UndoableAction`].
//!
//! A [`sync::Synchroniser`] turns the changes under a node into byte messages for a copy of the
//! subtree elsewhere, such as in another process.
//!
//! With the `juce-compat` cargo feature, the `juce_compat` module reads and writes `ValueTree`s as
//! JUCE stores them.
//!
//! Application settings are separate from the store: a [`PropertySet`] is a thread-safe set of
//! named strings, a [`PropertiesFile`] is one that is
//! loaded from a file and saved after changes, and [`PropertiesFileOptions`] say where that file
//! belongs and how it is stored. [`ApplicationProperties`] opens an application's user and
//! all-users files.
//!
//! ```
//! use syrp_state::Store;
//! use syrp_var::{Identifier, Var};
//!
//! syrp_loop_api::ManualLoop::new().with_token(|mt| {
//!     let store = Store::new();
//!     let root = store.create(mt, Identifier::new("Root"));
//!     let voice = store.create(mt, Identifier::new("Voice"));
//!     store.add_child(mt, &root, &voice, None).unwrap();
//!     store.set_property(mt, &voice, Identifier::new("gain"), 0.5).unwrap();
//!     let first = store.child(&root, 0).unwrap().unwrap();
//!     assert_eq!(store.property(&first, Identifier::new("gain")).unwrap(), Some(Var::from(0.5)));
//! });
//! ```
//!
//! The store is `!Send`:
//! ```compile_fail
//! fn needs_send<T: Send>(_: T) {}
//! needs_send(syrp_state::Store::new());
//! ```

mod action;
mod application_properties;
mod binary;
mod copy;
mod delivery;
mod error;
#[cfg(feature = "juce-compat")]
mod juce_binary;
#[cfg(feature = "juce-compat")]
pub mod juce_compat;
#[cfg(feature = "juce-compat")]
mod juce_properties;
#[cfg(feature = "juce-compat")]
mod juce_text;
#[cfg(feature = "juce-compat")]
mod juce_xml;
mod log;
mod node;
pub mod persist;
mod properties_file;
mod properties_format;
mod properties_options;
mod property_set;
mod store;
pub mod sync;
mod undo;

pub use action::UndoableAction;
pub use application_properties::ApplicationProperties;
pub use delivery::Subscription;
pub use error::{StateError, StateErrorKind, StreamError};
pub use log::{Change, LogCursor, LogRecord};
pub use node::{NodeKey, NodeRef, Properties};
pub use properties_file::PropertiesFile;
pub use properties_options::{PropertiesFileOptions, StorageFormat};
pub use property_set::{PropertySet, PropertyText};
pub use store::Store;
pub use syrp_error::Diagnostic;
pub use undo::UndoManager;
