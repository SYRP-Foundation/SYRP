//! B4: requests from assistive technology reach the right callback or setter.

mod common;

use std::{cell::RefCell, rc::Rc};

use common::{Field, Grid, Number, node, request};
use syrp_a11y::{
    ActionKind, Actions, AnnouncementPriority, Element, ElementId, Handled, Role, State,
    TreeBuilder, ValueInterface,
};
use syrp_peer_api::accesskit::{
    Action, ActionData, NodeId, TextPosition, TextSelection, TreeId, Uuid,
};

type Log = Rc<RefCell<Vec<ActionKind>>>;

fn logged(log: &Log, kinds: &[ActionKind]) -> Actions {
    kinds.iter().fold(Actions::new(), |actions, &kind| {
        let log = Rc::clone(log);
        actions.with(kind, move || log.borrow_mut().push(kind))
    })
}

fn built(element: Element) -> TreeBuilder {
    let mut builder = TreeBuilder::new();
    builder.update(element).unwrap();
    builder
}

fn text(s: &str) -> Option<ActionData> {
    Some(ActionData::Value(s.into()))
}

#[test]
fn b4_click_prefers_toggle_on_checkable_elements() {
    let both = [ActionKind::Press, ActionKind::Toggle];
    for (state, kinds, expected) in [
        (State::new(), &both[..], ActionKind::Press),
        (State::new().with_checkable(), &both[..], ActionKind::Toggle),
        (State::new(), &both[1..], ActionKind::Toggle),
        (State::new().with_checkable(), &both[..1], ActionKind::Press),
    ] {
        let log = Log::default();
        let button = Element::new(1, Role::Button).with_state(state);
        let mut builder = built(button.with_actions(logged(&log, kinds)));
        assert_eq!(
            builder.handle(request(1, Action::Click, None)),
            Handled::Done
        );
        assert_eq!(*log.borrow(), [expected]);
    }
}

#[test]
fn b4_expand_and_collapse_show_the_menu_when_needed() {
    let log = Log::default();
    let state = State::new().with_expandable().with_expanded();
    let combo = Element::new(1, Role::ComboBox).with_state(state);
    let mut builder = built(combo.with_actions(logged(&log, &[ActionKind::ShowMenu])));
    assert_eq!(
        builder.handle(request(1, Action::Expand, None)),
        Handled::Done
    );
    assert!(log.borrow().is_empty());
    assert_eq!(
        builder.handle(request(1, Action::Collapse, None)),
        Handled::Done
    );
    assert_eq!(
        builder.handle(request(1, Action::ShowContextMenu, None)),
        Handled::Done
    );
    assert_eq!(*log.borrow(), [ActionKind::ShowMenu; 2]);
}

#[test]
fn b4_focus_moves_with_the_next_update() {
    let log = Log::default();
    let tree = |focused: Option<u32>| {
        let children = [2, 3, 4].map(|id| {
            let state = State::new().with_focusable();
            let state = if focused == Some(id) {
                state.with_focused()
            } else {
                state
            };
            let button = Element::new(id, Role::Button).with_state(state);
            button.with_actions(logged(&log, &[ActionKind::Focus]))
        });
        Element::new(1, Role::Window).with_children(children)
    };
    let mut builder = built(tree(Some(2)));
    assert_eq!(
        builder.handle(request(3, Action::Focus, None)),
        Handled::Done
    );
    assert_eq!(
        (builder.focus(), log.borrow().len()),
        (Some(ElementId::from(3)), 1)
    );
    // Holds while the elements still say what they said, until they say something else.
    assert_eq!(builder.update(tree(Some(2))).unwrap().focus, NodeId(3));
    assert_eq!(builder.update(tree(Some(3))).unwrap().focus, NodeId(3));
    assert_eq!(builder.update(tree(Some(4))).unwrap().focus, NodeId(4));
    assert_eq!(builder.update(tree(None)).unwrap().focus, NodeId(1));
}

#[test]
fn b4_requests_for_missing_elements_are_not_found() {
    let log = Log::default();
    let press = || logged(&log, &[ActionKind::Press]);
    let button = |id| Element::new(id, Role::Button).with_actions(press());
    let field = Element::new(4, Role::EditableText).with_text(Field::new("a"));
    let ignored = button(3).with_state(State::new().with_ignored());
    let window = Element::new(1, Role::Window).with_children([button(2), ignored, field]);
    let mut builder = TreeBuilder::new();
    assert_eq!(
        builder.handle(request(2, Action::Click, None)),
        Handled::NotFound
    );
    let run = node(&builder.update(window).unwrap(), 4).children()[0];
    assert_eq!(
        builder.handle(request(3, Action::Click, None)),
        Handled::NotFound
    );
    assert_eq!(
        builder.handle(request(run.0, Action::Click, None)),
        Handled::Unsupported
    );

    builder.update(Element::new(1, Role::Window)).unwrap();
    for id in [2, 4, run.0, u64::MAX] {
        assert_eq!(
            builder.handle(request(id, Action::Click, None)),
            Handled::NotFound
        );
    }
    let elsewhere = TreeId(Uuid::from_u128(1));
    let other = syrp_peer_api::ActionRequest {
        target_tree: elsewhere,
        ..request(1, Action::Click, None)
    };
    assert_eq!(builder.handle(other), Handled::NotFound);
    assert!(log.borrow().is_empty());
}

#[test]
fn b4_announcements_take_no_actions() {
    let mut builder = built(Element::new(1, Role::Window));
    let update = builder
        .announce("Saved", AnnouncementPriority::Low)
        .unwrap();
    let id = node(&update, 1).children()[0].0;
    assert_eq!(
        builder.handle(request(id, Action::Click, None)),
        Handled::Unsupported
    );
}

#[test]
fn b4_values_are_set_and_stepped() {
    let number = Number::within(0.5, 0.0, 1.0, 0.25);
    let slider = ValueInterface::ranged(number.clone());
    let mut builder = built(Element::new(1, Role::Slider).with_value(slider));
    let mut run = |action, data| {
        (
            builder.handle(request(1, action, data)),
            *number.value.borrow(),
        )
    };
    assert_eq!(run(Action::Increment, None), (Handled::Done, 0.75));
    assert_eq!(run(Action::Decrement, None), (Handled::Done, 0.5));
    let numeric = |n| Some(ActionData::NumericValue(n));
    assert_eq!(run(Action::SetValue, numeric(7.0)), (Handled::Done, 1.0));
    assert_eq!(run(Action::Increment, None), (Handled::Done, 1.0));
    assert_eq!(run(Action::SetValue, text("0.1")), (Handled::Done, 0.1));
    assert_eq!(
        run(Action::SetValue, text("loud")),
        (Handled::Unsupported, 0.1)
    );
    assert_eq!(
        run(Action::SetValue, numeric(f64::NAN)),
        (Handled::Unsupported, 0.1)
    );
    assert_eq!(run(Action::SetValue, None), (Handled::Unsupported, 0.1));
}

#[test]
fn b4_smooth_values_step_by_a_hundredth_syrp_choice() {
    let number = Number::within(50.0, 0.0, 200.0, 0.0);
    let slider = ValueInterface::ranged(number.clone());
    let mut builder = built(Element::new(1, Role::Slider).with_value(slider));
    assert!(
        builder
            .handle(request(1, Action::Increment, None))
            .is_done()
    );
    assert_eq!(*number.value.borrow(), 52.0);
}

#[test]
fn b4_read_only_values_and_text_refuse_changes() {
    let number = Number {
        read_only: true,
        ..Number::within(0.5, 0.0, 1.0, 0.1)
    };
    let field = Field {
        read_only: true,
        ..Field::new("abc")
    };
    let bar = Element::new(2, Role::ProgressBar).with_value(ValueInterface::ranged(number));
    let label = Element::new(3, Role::StaticText).with_text(field.clone());
    let mut builder = built(Element::new(1, Role::Window).with_children([bar, label]));
    for (id, action) in [
        (2, Action::SetValue),
        (2, Action::Increment),
        (3, Action::SetValue),
        (3, Action::ReplaceSelectedText),
    ] {
        assert_eq!(
            builder.handle(request(id, action, text("0"))),
            Handled::Unsupported
        );
    }
    assert_eq!(*field.text.borrow(), "abc");
}

#[test]
fn b4_text_is_selected_replaced_and_set() {
    let field = Field::new("one\ntwo");
    let mut builder = TreeBuilder::new();
    let element = Element::new(1, Role::EditableText).with_text(field.clone());
    let runs = node(&builder.update(element).unwrap(), 1)
        .children()
        .to_vec();
    let at = |line: usize, character_index| TextPosition {
        node: runs[line],
        character_index,
    };
    let select = |anchor, focus| {
        Some(ActionData::SetTextSelection(TextSelection {
            anchor,
            focus,
        }))
    };

    let data = select(at(1, 3), at(0, 1)); // backwards, from the end of the text
    assert!(
        builder
            .handle(request(1, Action::SetTextSelection, data))
            .is_done()
    );
    assert_eq!(*field.selection.borrow(), 1..7);
    for bad in [select(at(0, 9), at(0, 0)), None] {
        let handled = builder.handle(request(1, Action::SetTextSelection, bad));
        assert_eq!(handled, Handled::Unsupported);
    }
    assert!(
        builder
            .handle(request(1, Action::ReplaceSelectedText, text("k")))
            .is_done()
    );
    assert_eq!(
        (&**field.text.borrow(), field.selection.borrow().clone()),
        ("ok", 2..2)
    );
    assert!(
        builder
            .handle(request(1, Action::SetValue, text("new")))
            .is_done()
    );
    assert_eq!(*field.text.borrow(), "new");
}

#[test]
fn b4_cells_scroll_into_view_through_their_table() {
    let (grid, log) = (Grid::default(), Log::default());
    let raising = Element::new(200, Role::Cell).with_actions(logged(&log, &[ActionKind::Raise]));
    let table = Element::new(1, Role::Table).with_table(grid.clone());
    let cells = [
        Element::new(101, Role::Cell),
        raising,
        Element::new(2, Role::Label),
    ];
    let mut builder = built(table.with_children(cells));
    let mut show = |id| builder.handle(request(id, Action::ScrollIntoView, None));
    assert_eq!(
        (show(101), show(200), show(2)),
        (Handled::Done, Handled::Done, Handled::Unsupported)
    );
    assert_eq!(
        (&*grid.shown.borrow(), &*log.borrow()),
        (&vec![101], &vec![ActionKind::Raise])
    );
}
