//! What a user can do to an element through assistive technology.

use std::fmt;

use syrp_peer_api::accesskit::Action;

/// A kind of action an element can offer.
///
/// ```
/// use syrp_a11y::ActionKind;
/// use syrp_peer_api::accesskit::Action;
/// assert_eq!(ActionKind::ShowMenu.to_accesskit(), Action::ShowContextMenu);
/// ```
#[doc(alias = "AccessibilityActionType")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ActionKind {
    /// The user "clicks" the element.
    Press,
    /// The user flips the element's state, such as a toggle button or a list item's
    /// selection.
    Toggle,
    /// The element is given the focus.
    Focus,
    /// The user opens the element's menu or popup, or shows or hides its contents.
    ShowMenu,
    /// The element should be brought into view, for example by scrolling. Syrp's addition:
    /// JUCE's documentation has no such action.
    Raise,
}

impl ActionKind {
    /// Every kind.
    ///
    /// ```
    /// assert_eq!(syrp_a11y::ActionKind::ALL.len(), 5);
    /// ```
    pub const ALL: [Self; 5] = [
        Self::Press,
        Self::Toggle,
        Self::Focus,
        Self::ShowMenu,
        Self::Raise,
    ];

    /// The AccessKit action that triggers this kind: `Click` for both [`ActionKind::Press`]
    /// and [`ActionKind::Toggle`], `Focus`, `ShowContextMenu` and `ScrollIntoView`.
    /// An expandable element's [`ActionKind::ShowMenu`] is also triggered by `Expand` and
    /// `Collapse`.
    ///
    /// ```
    /// use syrp_a11y::ActionKind;
    /// use syrp_peer_api::accesskit::Action;
    /// assert_eq!(ActionKind::Raise.to_accesskit(), Action::ScrollIntoView);
    /// ```
    #[must_use]
    pub const fn to_accesskit(self) -> Action {
        match self {
            Self::Press | Self::Toggle => Action::Click,
            Self::Focus => Action::Focus,
            Self::ShowMenu => Action::ShowContextMenu,
            Self::Raise => Action::ScrollIntoView,
        }
    }

    /// The kinds an AccessKit action can trigger, in the order they are tried. For `Click`,
    /// a checkable element tries [`ActionKind::Toggle`] first instead.
    ///
    /// ```
    /// use syrp_a11y::ActionKind;
    /// use syrp_peer_api::accesskit::Action;
    /// assert_eq!(ActionKind::from_accesskit(Action::Focus), [ActionKind::Focus]);
    /// assert!(ActionKind::from_accesskit(Action::ScrollUp).is_empty());
    /// ```
    #[must_use]
    pub const fn from_accesskit(action: Action) -> &'static [Self] {
        match action {
            Action::Click => &[Self::Press, Self::Toggle],
            Action::Focus => &[Self::Focus],
            Action::ShowContextMenu | Action::Expand | Action::Collapse => &[Self::ShowMenu],
            Action::ScrollIntoView => &[Self::Raise],
            _ => &[],
        }
    }
}

/// The actions an element offers, each with the callback that performs it. Callbacks run
/// inside [`TreeBuilder::handle`](crate::TreeBuilder::handle), on the thread that calls it.
///
/// ```
/// use std::{cell::Cell, rc::Rc};
/// use syrp_a11y::{ActionKind, Actions};
/// let presses = Rc::new(Cell::new(0));
/// let seen = Rc::clone(&presses);
/// let mut actions = Actions::new().with(ActionKind::Press, move || seen.set(seen.get() + 1));
/// assert!(actions.invoke(ActionKind::Press));
/// assert!(!actions.invoke(ActionKind::Toggle));
/// assert_eq!(presses.get(), 1);
/// ```
#[doc(alias = "AccessibilityActions")]
#[derive(Default)]
pub struct Actions {
    callbacks: [Option<Box<dyn FnMut()>>; ActionKind::ALL.len()],
}

impl Actions {
    /// No actions.
    ///
    /// ```
    /// assert!(!syrp_a11y::Actions::new().contains(syrp_a11y::ActionKind::Press));
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds an action, replacing an earlier one of the same kind.
    ///
    /// ```
    /// use syrp_a11y::{ActionKind, Actions};
    /// assert!(Actions::new().with(ActionKind::Focus, || {}).contains(ActionKind::Focus));
    /// ```
    #[doc(alias = "addAction")]
    #[must_use]
    pub fn with(mut self, kind: ActionKind, callback: impl FnMut() + 'static) -> Self {
        self.callbacks[kind as usize] = Some(Box::new(callback));
        self
    }

    /// Whether an action of this kind was added.
    ///
    /// ```
    /// use syrp_a11y::{ActionKind, Actions};
    /// assert!(!Actions::new().contains(ActionKind::ShowMenu));
    /// ```
    #[must_use]
    pub fn contains(&self, kind: ActionKind) -> bool {
        self.callbacks[kind as usize].is_some()
    }

    /// Runs the callback for `kind` and returns true, or returns false if there is none.
    ///
    /// ```
    /// use syrp_a11y::{ActionKind, Actions};
    /// assert!(Actions::new().with(ActionKind::Raise, || {}).invoke(ActionKind::Raise));
    /// ```
    pub fn invoke(&mut self, kind: ActionKind) -> bool {
        let callback = self.callbacks[kind as usize].as_mut();
        callback.map(|run| run()).is_some()
    }
}

impl fmt::Debug for Actions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kinds = ActionKind::ALL.into_iter().filter(|&k| self.contains(k));
        f.debug_set().entries(kinds).finish()
    }
}
