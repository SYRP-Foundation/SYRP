//! The state of an element, as a set of flags.

use std::fmt;

use syrp_peer_api::accesskit::{Action, Node, Toggled};

/// An element's state: a set of flags, none of them set by default. The flags are
/// independent, so set [`State::with_checkable`] as well as [`State::with_checked`].
///
/// ```
/// use syrp_a11y::State;
/// let state = State::new().with_checkable().with_checked();
/// assert!(state.is_checked() && !state.is_focusable());
/// assert_eq!(state.without_checked(), State::new().with_checkable());
/// ```
#[doc(alias = "AccessibleState")]
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct State(u16);

const CHECKABLE: u16 = 1 << 0;
const CHECKED: u16 = 1 << 1;
const COLLAPSED: u16 = 1 << 2;
const EXPANDABLE: u16 = 1 << 3;
const EXPANDED: u16 = 1 << 4;
const FOCUSABLE: u16 = 1 << 5;
const FOCUSED: u16 = 1 << 6;
const IGNORED: u16 = 1 << 7;
const SELECTABLE: u16 = 1 << 8;
const MULTI_SELECTABLE: u16 = 1 << 9;
const SELECTED: u16 = 1 << 10;
const ACCESSIBLE_OFFSCREEN: u16 = 1 << 11;

const NAMES: [(u16, &str); 12] = [
    (CHECKABLE, "checkable"),
    (CHECKED, "checked"),
    (COLLAPSED, "collapsed"),
    (EXPANDABLE, "expandable"),
    (EXPANDED, "expanded"),
    (FOCUSABLE, "focusable"),
    (FOCUSED, "focused"),
    (IGNORED, "ignored"),
    (SELECTABLE, "selectable"),
    (MULTI_SELECTABLE, "multi_selectable"),
    (SELECTED, "selected"),
    (ACCESSIBLE_OFFSCREEN, "accessible_offscreen"),
];

impl State {
    /// No flags set.
    ///
    /// ```
    /// assert_eq!(syrp_a11y::State::new(), syrp_a11y::State::default());
    /// ```
    #[must_use]
    pub const fn new() -> Self {
        Self(0)
    }

    const fn has(self, flag: u16) -> bool {
        self.0 & flag != 0
    }

    /// This state, and the element can be on or off.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(State::new().with_checkable().is_checkable());
    /// ```
    #[doc(alias = "withCheckable")]
    #[must_use]
    pub const fn with_checkable(self) -> Self {
        Self(self.0 | CHECKABLE)
    }

    /// This state without the flag that the element can be on or off.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().with_checkable().without_checkable().is_checkable());
    /// ```
    #[must_use]
    pub const fn without_checkable(self) -> Self {
        Self(self.0 & !CHECKABLE)
    }

    /// Whether the element can be on or off.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().is_checkable());
    /// ```
    #[doc(alias = "isCheckable")]
    #[must_use]
    pub const fn is_checkable(self) -> bool {
        self.has(CHECKABLE)
    }

    /// This state, and the element is on.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(State::new().with_checked().is_checked());
    /// ```
    #[doc(alias = "withChecked")]
    #[must_use]
    pub const fn with_checked(self) -> Self {
        Self(self.0 | CHECKED)
    }

    /// This state without the flag that the element is on.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().with_checked().without_checked().is_checked());
    /// ```
    #[must_use]
    pub const fn without_checked(self) -> Self {
        Self(self.0 & !CHECKED)
    }

    /// Whether the element is on.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().is_checked());
    /// ```
    #[doc(alias = "isChecked")]
    #[must_use]
    pub const fn is_checked(self) -> bool {
        self.has(CHECKED)
    }

    /// This state, and the element has its contents hidden.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(State::new().with_collapsed().is_collapsed());
    /// ```
    #[doc(alias = "withCollapsed")]
    #[must_use]
    pub const fn with_collapsed(self) -> Self {
        Self(self.0 | COLLAPSED)
    }

    /// This state without the flag that the element has its contents hidden.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().with_collapsed().without_collapsed().is_collapsed());
    /// ```
    #[must_use]
    pub const fn without_collapsed(self) -> Self {
        Self(self.0 & !COLLAPSED)
    }

    /// Whether the element has its contents hidden.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().is_collapsed());
    /// ```
    #[doc(alias = "isCollapsed")]
    #[must_use]
    pub const fn is_collapsed(self) -> bool {
        self.has(COLLAPSED)
    }

    /// This state, and the element can show and hide its contents.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(State::new().with_expandable().is_expandable());
    /// ```
    #[doc(alias = "withExpandable")]
    #[must_use]
    pub const fn with_expandable(self) -> Self {
        Self(self.0 | EXPANDABLE)
    }

    /// This state without the flag that the element can show and hide its contents.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().with_expandable().without_expandable().is_expandable());
    /// ```
    #[must_use]
    pub const fn without_expandable(self) -> Self {
        Self(self.0 & !EXPANDABLE)
    }

    /// Whether the element can show and hide its contents.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().is_expandable());
    /// ```
    #[doc(alias = "isExpandable")]
    #[must_use]
    pub const fn is_expandable(self) -> bool {
        self.has(EXPANDABLE)
    }

    /// This state, and the element has its contents shown.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(State::new().with_expanded().is_expanded());
    /// ```
    #[doc(alias = "withExpanded")]
    #[must_use]
    pub const fn with_expanded(self) -> Self {
        Self(self.0 | EXPANDED)
    }

    /// This state without the flag that the element has its contents shown.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().with_expanded().without_expanded().is_expanded());
    /// ```
    #[must_use]
    pub const fn without_expanded(self) -> Self {
        Self(self.0 & !EXPANDED)
    }

    /// Whether the element has its contents shown.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().is_expanded());
    /// ```
    #[doc(alias = "isExpanded")]
    #[must_use]
    pub const fn is_expanded(self) -> bool {
        self.has(EXPANDED)
    }

    /// This state, and the element can take the focus.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(State::new().with_focusable().is_focusable());
    /// ```
    #[doc(alias = "withFocusable")]
    #[must_use]
    pub const fn with_focusable(self) -> Self {
        Self(self.0 | FOCUSABLE)
    }

    /// This state without the flag that the element can take the focus.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().with_focusable().without_focusable().is_focusable());
    /// ```
    #[must_use]
    pub const fn without_focusable(self) -> Self {
        Self(self.0 & !FOCUSABLE)
    }

    /// Whether the element can take the focus.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().is_focusable());
    /// ```
    #[doc(alias = "isFocusable")]
    #[must_use]
    pub const fn is_focusable(self) -> bool {
        self.has(FOCUSABLE)
    }

    /// This state, and the element has the focus.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(State::new().with_focused().is_focused());
    /// ```
    #[doc(alias = "withFocused")]
    #[must_use]
    pub const fn with_focused(self) -> Self {
        Self(self.0 | FOCUSED)
    }

    /// This state without the flag that the element has the focus.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().with_focused().without_focused().is_focused());
    /// ```
    #[must_use]
    pub const fn without_focused(self) -> Self {
        Self(self.0 & !FOCUSED)
    }

    /// Whether the element has the focus.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().is_focused());
    /// ```
    #[doc(alias = "isFocused")]
    #[must_use]
    pub const fn is_focused(self) -> bool {
        self.has(FOCUSED)
    }

    /// This state, and the element is left out, its children taking its place.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(State::new().with_ignored().is_ignored());
    /// ```
    #[doc(alias = "withIgnored")]
    #[must_use]
    pub const fn with_ignored(self) -> Self {
        Self(self.0 | IGNORED)
    }

    /// This state without the flag that the element is left out, its children taking its place.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().with_ignored().without_ignored().is_ignored());
    /// ```
    #[must_use]
    pub const fn without_ignored(self) -> Self {
        Self(self.0 & !IGNORED)
    }

    /// Whether the element is left out, its children taking its place.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().is_ignored());
    /// ```
    #[doc(alias = "isIgnored")]
    #[must_use]
    pub const fn is_ignored(self) -> bool {
        self.has(IGNORED)
    }

    /// This state, and the element can be selected.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(State::new().with_selectable().is_selectable());
    /// ```
    #[doc(alias = "withSelectable")]
    #[must_use]
    pub const fn with_selectable(self) -> Self {
        Self(self.0 | SELECTABLE)
    }

    /// This state without the flag that the element can be selected.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().with_selectable().without_selectable().is_selectable());
    /// ```
    #[must_use]
    pub const fn without_selectable(self) -> Self {
        Self(self.0 & !SELECTABLE)
    }

    /// Whether the element can be selected.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().is_selectable());
    /// ```
    #[doc(alias = "isSelectable")]
    #[must_use]
    pub const fn is_selectable(self) -> bool {
        self.has(SELECTABLE)
    }

    /// This state, and the element lets several of its items be selected at once.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(State::new().with_multi_selectable().is_multi_selectable());
    /// ```
    #[doc(alias = "withMultiSelectable")]
    #[must_use]
    pub const fn with_multi_selectable(self) -> Self {
        Self(self.0 | MULTI_SELECTABLE)
    }

    /// This state without the flag that the element lets several of its items be selected at once.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().with_multi_selectable().without_multi_selectable().is_multi_selectable());
    /// ```
    #[must_use]
    pub const fn without_multi_selectable(self) -> Self {
        Self(self.0 & !MULTI_SELECTABLE)
    }

    /// Whether the element lets several of its items be selected at once.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().is_multi_selectable());
    /// ```
    #[doc(alias = "isMultiSelectable")]
    #[must_use]
    pub const fn is_multi_selectable(self) -> bool {
        self.has(MULTI_SELECTABLE)
    }

    /// This state, and the element is selected.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(State::new().with_selected().is_selected());
    /// ```
    #[doc(alias = "withSelected")]
    #[must_use]
    pub const fn with_selected(self) -> Self {
        Self(self.0 | SELECTED)
    }

    /// This state without the flag that the element is selected.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().with_selected().without_selected().is_selected());
    /// ```
    #[must_use]
    pub const fn without_selected(self) -> Self {
        Self(self.0 & !SELECTED)
    }

    /// Whether the element is selected.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().is_selected());
    /// ```
    #[doc(alias = "isSelected")]
    #[must_use]
    pub const fn is_selected(self) -> bool {
        self.has(SELECTED)
    }

    /// This state, and the element stays reachable while scrolled out of its parent's bounds.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(State::new().with_accessible_offscreen().is_accessible_offscreen());
    /// ```
    #[doc(alias = "withAccessibleOffscreen")]
    #[must_use]
    pub const fn with_accessible_offscreen(self) -> Self {
        Self(self.0 | ACCESSIBLE_OFFSCREEN)
    }

    /// This state without the flag that the element stays reachable while scrolled out of its parent's bounds.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().with_accessible_offscreen().without_accessible_offscreen().is_accessible_offscreen());
    /// ```
    #[must_use]
    pub const fn without_accessible_offscreen(self) -> Self {
        Self(self.0 & !ACCESSIBLE_OFFSCREEN)
    }

    /// Whether the element stays reachable while scrolled out of its parent's bounds.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// assert!(!State::new().is_accessible_offscreen());
    /// ```
    #[doc(alias = "isAccessibleOffscreen")]
    #[must_use]
    pub const fn is_accessible_offscreen(self) -> bool {
        self.has(ACCESSIBLE_OFFSCREEN)
    }

    /// Copies the flags into a node's properties. Checkable or checked gives a toggle
    /// state; expandable, expanded or collapsed an expanded property (expanded wins over
    /// collapsed); selectable or selected a selected property; focusable the focus action.
    /// The other three concern the tree and not the node, so
    /// they are applied where the tree is built.
    ///
    /// ```
    /// use syrp_a11y::State;
    /// use syrp_peer_api::accesskit::{Node, Role, Toggled};
    /// let mut node = Node::new(Role::CheckBox);
    /// State::new().with_checkable().apply(&mut node);
    /// assert_eq!(node.toggled(), Some(Toggled::False));
    /// ```
    pub fn apply(self, node: &mut Node) {
        if self.is_checkable() || self.is_checked() {
            node.set_toggled(Toggled::from(self.is_checked()));
        }
        if self.is_expandable() || self.is_expanded() || self.is_collapsed() {
            node.set_expanded(self.is_expanded());
        }
        if self.is_selectable() || self.is_selected() {
            node.set_selected(self.is_selected());
        }
        if self.is_multi_selectable() {
            node.set_multiselectable();
        }
        if self.is_focusable() {
            node.add_action(Action::Focus);
        }
    }
}

impl fmt::Debug for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let set = NAMES.iter().filter(|(flag, _)| self.has(*flag));
        f.debug_set().entries(set.map(|(_, name)| name)).finish()
    }
}
