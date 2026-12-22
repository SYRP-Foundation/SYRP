//! Accessibility for Syrp: a JUCE-shaped description of the elements on screen, turned into
//! the [`accesskit`](syrp_peer_api::accesskit) trees that screen readers, test scripts and
//! inspection tools read.
//!
//! An [`Element`] says what something is ([`Role`]), what it is called, the [`State`] it is
//! in, what can be done to it ([`Actions`]) and, if it has them, its value, text, table or
//! cell. [`TreeBuilder`] turns a tree of elements into updates for
//! [`Peer::update_accessibility`](syrp_peer_api::Peer::update_accessibility), sending only
//! what changed. [`A11yTree`] reads those updates the way a screen reader does, for tests and
//! scripts, and the `bridge` module hands them to the operating system.
//!
//! ```
//! use syrp_a11y::{Element, Role, State, TreeBuilder};
//! let window = Element::new(1, Role::Window).with_title("Synth").with_child(
//!     Element::new(2, Role::ToggleButton)
//!         .with_title("Bypass")
//!         .with_state(State::new().with_checkable()),
//! );
//! let update = TreeBuilder::new().update(window)?;
//! assert_eq!(update.nodes.len(), 2);
//! # Ok::<(), syrp_a11y::A11yError>(())
//! ```

mod actions;
#[cfg(any(
    windows,
    target_os = "macos",
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
pub mod bridge;
mod consumer;
mod element;
mod error;
mod interfaces;
mod role;
mod routing;
mod state;
mod text;
mod tree;

pub use actions::{ActionKind, Actions};
pub use consumer::{A11yNode, A11yTree};
pub use element::{Element, ElementId};
pub use error::A11yError;
pub use interfaces::{
    CellInterface, NumericValue, RangedValue, TableInterface, TextInterface, TextValue,
    ValueInterface, ValueRange,
};
pub use role::Role;
pub use routing::Handled;
pub use state::State;
pub use tree::{AnnouncementPriority, TreeBuilder};
