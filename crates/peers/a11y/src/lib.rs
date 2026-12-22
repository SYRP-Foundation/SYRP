//! Accessibility for Syrp: a JUCE-shaped description of the elements on screen, in terms of
//! [`accesskit`](syrp_peer_api::accesskit), which carries it to screen readers.
//!
//! So far: what an element is ([`Role`]), the [`State`] it is in, and what can be done to it
//! ([`Actions`]).
//!
//! ```
//! use syrp_a11y::{ActionKind, Actions, Role, State};
//! use syrp_peer_api::accesskit;
//! assert_eq!(Role::ToggleButton.to_accesskit(), accesskit::Role::CheckBox);
//! let bypass = State::new().with_checkable().with_checked();
//! assert!(bypass.is_checked());
//! assert!(Actions::new().with(ActionKind::Toggle, || {}).contains(ActionKind::Toggle));
//! ```

mod actions;
mod role;
mod state;

pub use actions::{ActionKind, Actions};
pub use role::Role;
pub use state::State;
