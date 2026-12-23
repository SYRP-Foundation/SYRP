//! Accessibility for Syrp: a JUCE-shaped description of the elements on screen, in terms of
//! [`accesskit`](syrp_peer_api::accesskit), which carries it to screen readers.
//!
//! An [`Element`] says what something is ([`Role`]), what it is called, the [`State`] it is
//! in, what can be done to it ([`Actions`]) and, if it has them, its value, text, table or
//! cell.
//!
//! ```
//! use syrp_a11y::{Element, Role, State};
//! let window = Element::new(1, Role::Window).with_title("Synth").with_child(
//!     Element::new(2, Role::ToggleButton)
//!         .with_title("Bypass")
//!         .with_state(State::new().with_checkable()),
//! );
//! assert_eq!(window.role(), Role::Window);
//! ```

mod actions;
#[expect(
    dead_code,
    reason = "the tree builder of the next increment reads elements"
)]
mod element;
mod interfaces;
mod role;
mod state;

pub use actions::{ActionKind, Actions};
pub use element::{Element, ElementId};
pub use interfaces::{
    CellInterface, NumericValue, RangedValue, TableInterface, TextInterface, TextValue,
    ValueInterface, ValueRange,
};
pub use role::Role;
pub use state::State;
