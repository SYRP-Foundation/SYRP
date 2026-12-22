//! B1: roles, actions and state.

use std::{cell::RefCell, rc::Rc};

use syrp_a11y::{ActionKind, Actions, Role, State};
use syrp_peer_api::accesskit::{self, Action, Node, Toggled};

#[test]
fn b1_every_role_maps_and_comes_back() {
    for role in Role::ALL {
        let node = role.to_accesskit();
        let back = Role::from_accesskit(node).unwrap_or_else(|| panic!("{role:?} is lost"));
        assert_eq!(back.to_accesskit(), node, "{role:?}");
        let shares = matches!(role, Role::Label | Role::SplashScreen);
        assert_eq!(back == role, !shares, "{role:?}");
    }
}

#[test]
fn b1_role_list_has_no_repeats() {
    for (i, role) in Role::ALL.iter().enumerate() {
        assert_eq!(Role::ALL.iter().position(|r| r == role), Some(i));
    }
}

#[test]
fn b1_roles_without_a_close_match_syrp_choice() {
    use accesskit::Role as A;
    for (role, node) in [
        (Role::ToggleButton, A::CheckBox),
        (Role::StaticText, A::Label),
        (Role::PopupMenu, A::Menu),
        (Role::TableHeader, A::RowGroup),
        (Role::Column, A::ColumnHeader),
        (Role::List, A::ListBox),
        (Role::ListItem, A::ListBoxOption),
        (Role::SplashScreen, A::Window),
        (Role::Ignored, A::GenericContainer),
        (Role::Unspecified, A::Unknown),
    ] {
        assert_eq!(role.to_accesskit(), node, "{role:?}");
    }
}

#[test]
fn b1_every_action_kind_maps_and_comes_back() {
    for kind in ActionKind::ALL {
        let kinds = ActionKind::from_accesskit(kind.to_accesskit());
        assert!(kinds.contains(&kind), "{kind:?}");
    }
    assert_eq!(
        ActionKind::from_accesskit(Action::Expand),
        [ActionKind::ShowMenu]
    );
    assert_eq!(
        ActionKind::from_accesskit(Action::Collapse),
        [ActionKind::ShowMenu]
    );
}

#[test]
fn b1_raise_scrolls_into_view_syrp_choice() {
    assert_eq!(ActionKind::Raise.to_accesskit(), Action::ScrollIntoView);
}

#[test]
fn b1_actions_run_their_own_callback() {
    let ran = Rc::new(RefCell::new(Vec::new()));
    let mut actions = Actions::new();
    for kind in ActionKind::ALL {
        assert!(!actions.contains(kind) && !actions.invoke(kind));
        let ran = Rc::clone(&ran);
        actions = actions.with(kind, move || ran.borrow_mut().push(kind));
    }
    for kind in ActionKind::ALL {
        assert!(actions.contains(kind) && actions.invoke(kind));
    }
    assert_eq!(*ran.borrow(), ActionKind::ALL);
}

#[test]
fn b1_a_second_callback_replaces_the_first() {
    let ran = Rc::new(RefCell::new(Vec::new()));
    let (first, second) = (Rc::clone(&ran), Rc::clone(&ran));
    let mut actions = Actions::new()
        .with(ActionKind::Press, move || first.borrow_mut().push(1))
        .with(ActionKind::Press, move || second.borrow_mut().push(2));
    actions.invoke(ActionKind::Press);
    assert_eq!(*ran.borrow(), [2]);
}

/// How to set, clear and read one flag.
type Flag = (fn(State) -> State, fn(State) -> State, fn(State) -> bool);

const FLAGS: [Flag; 12] = [
    (
        State::with_checkable,
        State::without_checkable,
        State::is_checkable,
    ),
    (
        State::with_checked,
        State::without_checked,
        State::is_checked,
    ),
    (
        State::with_collapsed,
        State::without_collapsed,
        State::is_collapsed,
    ),
    (
        State::with_expandable,
        State::without_expandable,
        State::is_expandable,
    ),
    (
        State::with_expanded,
        State::without_expanded,
        State::is_expanded,
    ),
    (
        State::with_focusable,
        State::without_focusable,
        State::is_focusable,
    ),
    (
        State::with_focused,
        State::without_focused,
        State::is_focused,
    ),
    (
        State::with_ignored,
        State::without_ignored,
        State::is_ignored,
    ),
    (
        State::with_selectable,
        State::without_selectable,
        State::is_selectable,
    ),
    (
        State::with_multi_selectable,
        State::without_multi_selectable,
        State::is_multi_selectable,
    ),
    (
        State::with_selected,
        State::without_selected,
        State::is_selected,
    ),
    (
        State::with_accessible_offscreen,
        State::without_accessible_offscreen,
        State::is_accessible_offscreen,
    ),
];

#[test]
fn b1_state_flags_are_independent() {
    let all = FLAGS
        .iter()
        .fold(State::new(), |state, (with, _, _)| with(state));
    for (i, (with, without, _)) in FLAGS.iter().enumerate() {
        for (j, (_, _, is)) in FLAGS.iter().enumerate() {
            assert_eq!(is(with(State::new())), i == j);
            assert_eq!(is(without(all)), i != j);
        }
    }
}

#[test]
fn b1_state_debug_names_the_flags() {
    let state = State::new().with_checked().with_focusable();
    assert_eq!(format!("{state:?}"), r#"{"checked", "focusable"}"#);
}

#[test]
fn b1_state_becomes_node_properties() {
    let node = |state: State| {
        let mut node = Node::new(accesskit::Role::CheckBox);
        state.apply(&mut node);
        (node.toggled(), node.is_expanded(), node.is_selected())
    };
    let new = State::new;
    assert_eq!(node(new()), (None, None, None));
    assert_eq!(node(new().with_checkable()).0, Some(Toggled::False));
    assert_eq!(node(new().with_checked()).0, Some(Toggled::True));
    assert_eq!(node(new().with_expandable()).1, Some(false));
    assert_eq!(node(new().with_expanded().with_collapsed()).1, Some(true));
    assert_eq!(node(new().with_selectable()).2, Some(false));
    assert_eq!(node(new().with_selected()).2, Some(true));
}
