//! B6: the headless reader sees what a screen reader would.

mod common;

use common::{Field, Number};
use std::{cell::Cell, rc::Rc};
use syrp_a11y::{
    A11yError, A11yTree, ActionKind, Actions, AnnouncementPriority, Element, Role, State,
    TreeBuilder, ValueInterface,
};
use syrp_error::Diagnostic;
use syrp_geom::Rect;
use syrp_loop_api::ManualLoop;
use syrp_peer_api::{
    Desktop, PeerOptions, TreeUpdate,
    accesskit::{self, Action, Node, NodeId, TreeId, TreeInfo},
    headless::{HeadlessDesktop, Request},
};

fn read(root: Element) -> A11yTree {
    let mut tree = A11yTree::new();
    tree.apply(TreeBuilder::new().update(root).unwrap())
        .unwrap();
    tree
}

fn names<'a>(nodes: impl Iterator<Item = syrp_a11y::A11yNode<'a>>) -> Vec<String> {
    nodes.map(|node| node.name().unwrap_or_default()).collect()
}

#[test]
fn b6_finds_nodes_by_role_name_and_state() {
    let on = State::new()
        .with_checkable()
        .with_checked()
        .with_focusable()
        .with_focused();
    let play = Element::new(2, Role::Button).with_title("Play");
    let bypass = Element::new(3, Role::ToggleButton)
        .with_title("Play")
        .with_state(on);
    let tree = read(Element::new(1, Role::Window).with_children([play, bypass]));
    assert_eq!(tree.find(Role::Button, "Play").unwrap().id(), NodeId(2));
    assert_eq!(tree.find(Role::ToggleButton, "Play").unwrap().state(), on);
    assert!(tree.find(Role::Button, "Stop").is_none());
    assert_eq!(
        tree.nodes().find(|n| n.state().is_checked()).unwrap().id(),
        NodeId(3)
    );
    assert_eq!(tree.focused().unwrap().id(), NodeId(3));
}

#[test]
fn b6_every_role_can_be_found() {
    for role in Role::ALL.into_iter().filter(|&role| role != Role::Ignored) {
        let element = Element::new(2, role).with_title("It");
        let tree = read(Element::new(1, Role::Group).with_child(element));
        assert_eq!(
            tree.find(role, "It").map(|n| n.id()),
            Some(NodeId(2)),
            "{role:?}"
        );
    }
}

#[test]
fn b6_children_are_those_a_screen_reader_shows() {
    let bounds = |y| Rect::new(0.0, y, 10.0, 10.0);
    let item = |id: u32, state| {
        let item = Element::new(id, Role::ListItem).with_title(id.to_string());
        item.with_bounds(bounds(f64::from(id - 2) * 10.0))
            .with_state(state)
    };
    let list = |state| {
        let items = (2..8).map(move |id| item(id, state));
        Element::new(1, Role::List)
            .with_bounds(bounds(0.0))
            .with_children(items)
    };
    // One past the edge stays, so that it can be scrolled to.
    assert_eq!(
        names(read(list(State::new())).children(NodeId(1))),
        ["2", "3"]
    );
    let offscreen = read(list(State::new().with_accessible_offscreen()));
    assert_eq!(offscreen.children(NodeId(1)).count(), 6);
    assert_eq!(offscreen.children(NodeId(99)).count(), 0);
}

#[test]
fn b6_text_and_values_are_read() {
    let field = Element::new(2, Role::EditableText).with_title("Name");
    let password = Field {
        protected: true,
        ..Field::new("secret")
    };
    let number = ValueInterface::numeric(Number::new(0.5));
    let tree = read(Element::new(1, Role::Window).with_children([
        field.with_text(Field::new("Bass")),
        Element::new(3, Role::EditableText).with_text(password),
        Element::new(4, Role::StaticText).with_text(Field::new("Read me")),
        Element::new(5, Role::Slider).with_value(number),
    ]));
    let value = |id| tree.node(NodeId(id)).unwrap().value();
    assert_eq!(value(2).as_deref(), Some("Bass"));
    assert_eq!(value(3).as_deref(), Some("••••••"));
    assert_eq!(
        tree.find(Role::StaticText, "Read me").unwrap().id(),
        NodeId(4)
    );
    assert_eq!(tree.node(NodeId(5)).unwrap().number(), Some(0.5));
    assert_eq!(tree.node(NodeId(2)).unwrap().children().count(), 0); // runs are not shown
}

#[test]
fn b6_bounds_are_physical() {
    let mut builder = TreeBuilder::new();
    builder.set_scale_factor(2.0);
    let button = Element::new(2, Role::Button).with_bounds(Rect::new(1.0, 2.0, 3.0, 4.0));
    let mut tree = A11yTree::new();
    tree.apply(
        builder
            .update(Element::new(1, Role::Window).with_child(button))
            .unwrap(),
    )
    .unwrap();
    let bounds = tree.node(NodeId(2)).unwrap().bounds();
    assert_eq!(bounds, Some(Rect::new(2.0, 4.0, 6.0, 8.0)));
}

#[test]
fn b6_requests_reach_the_builder() {
    let presses = Rc::new(Cell::new(0));
    let seen = Rc::clone(&presses);
    let press = Actions::new().with(ActionKind::Press, move || seen.set(seen.get() + 1));
    let state = State::new().with_focusable();
    let button = Element::new(2, Role::Button)
        .with_state(state)
        .with_actions(press);
    let field = Field::new("a");
    let input = Element::new(3, Role::EditableText).with_text(field.clone());
    let mut builder = TreeBuilder::new();
    let mut tree = A11yTree::new();
    let window = Element::new(1, Role::Window).with_children([button, input]);
    tree.apply(builder.update(window).unwrap()).unwrap();

    let button = tree.node(NodeId(2)).unwrap();
    assert!(button.supports(Action::Click) && !button.supports(Action::SetValue));
    assert!(builder.handle(button.click()).is_done());
    assert!(builder.handle(button.focus()).is_done());
    assert!(
        builder
            .handle(tree.node(NodeId(3)).unwrap().set_value("b"))
            .is_done()
    );
    assert_eq!((presses.get(), &**field.text.borrow()), (1, "b"));
    assert_eq!(builder.focus().unwrap().get(), 2);
}

#[test]
fn b6_announcements_are_in_the_tree() {
    let mut builder = TreeBuilder::new();
    let mut tree = A11yTree::new();
    tree.apply(builder.update(Element::new(1, Role::Window)).unwrap())
        .unwrap();
    for _ in 0..6 {
        tree.apply(
            builder
                .announce("Saved", AnnouncementPriority::High)
                .unwrap(),
        )
        .unwrap();
    }
    assert_eq!(names(tree.children(NodeId(1))), ["Saved"; 4]);
}

fn update(nodes: &[(u64, &[u64])], root: Option<u64>, focus: u64) -> TreeUpdate {
    let nodes = nodes.iter().map(|(id, children)| {
        let mut node = Node::new(accesskit::Role::Group);
        node.set_children(children.iter().map(|&id| NodeId(id)).collect::<Vec<_>>());
        (NodeId(*id), node)
    });
    TreeUpdate {
        nodes: nodes.collect(),
        tree: root.map(|root| TreeInfo::new(NodeId(root))),
        tree_id: TreeId::ROOT,
        focus: NodeId(focus),
    }
}

#[test]
fn b6_updates_that_do_not_fit_are_refused_and_change_nothing() {
    let mut tree = A11yTree::new();
    assert!(tree.apply(update(&[(1, &[])], None, 1)).is_err());
    tree.apply(update(&[(1, &[2]), (2, &[3]), (3, &[])], Some(1), 1))
        .unwrap();
    for (why, bad) in [
        ("missing child", update(&[(1, &[2, 9])], None, 1)),
        ("orphan", update(&[(9, &[])], None, 1)),
        (
            "removed but still sent",
            update(&[(1, &[]), (2, &[])], None, 1),
        ),
        ("two parents", update(&[(1, &[2, 3])], None, 1)),
        ("child listed twice", update(&[(1, &[2, 2])], None, 1)),
        ("cycle", update(&[(3, &[1])], None, 1)),
        ("node sent twice", update(&[(3, &[]), (3, &[])], None, 1)),
        ("focus missing", update(&[], None, 9)),
        ("focus removed", update(&[(2, &[])], None, 3)),
        ("root missing", update(&[], Some(9), 9)),
        ("root not sent", update(&[], Some(2), 2)),
        (
            "subtree",
            TreeUpdate {
                tree_id: TreeId(accesskit::Uuid::max()),
                ..update(&[], None, 1)
            },
        ),
    ] {
        let error = tree.apply(bad).expect_err(why);
        assert!(matches!(error, A11yError::InvalidUpdate(_)), "{why}");
        assert_eq!(error.code().as_str(), "SYRP-ACCESS-0051");
        assert_eq!(tree.nodes().count(), 3, "{why}");
    }
    tree.apply(update(&[(2, &[]), (1, &[3, 2])], None, 3))
        .unwrap();
    assert_eq!(
        tree.children(NodeId(1))
            .map(|n| n.id().0)
            .collect::<Vec<_>>(),
        [3, 2]
    );
}

#[test]
fn b6_a_root_can_trade_places_with_its_child() {
    let mut tree = A11yTree::new();
    tree.apply(update(&[(2, &[1]), (1, &[])], Some(2), 2))
        .unwrap();
    tree.apply(update(&[(1, &[2]), (2, &[])], Some(1), 1))
        .unwrap();
    assert_eq!(tree.root().unwrap().id(), NodeId(1));
}

#[test]
fn b6_reads_the_trees_a_headless_peer_received() {
    let mut desktop = HeadlessDesktop::new(1.0);
    ManualLoop::new().with_token(|mt| {
        let options = PeerOptions::top_level(Rect::new(0.0, 0.0, 100.0, 100.0));
        let mut peer = desktop
            .create_peer(mt, options, Box::new(|_, _| {}))
            .unwrap();
        let button = Element::new(2, Role::Button).with_title("Play");
        let window = Element::new(1, Role::Window).with_child(button);
        peer.update_accessibility(mt, TreeBuilder::new().update(window).unwrap());
    });

    let mut tree = A11yTree::new();
    for request in desktop.take_requests() {
        if let Request::UpdateAccessibility(_, update) = request {
            tree.apply(update).unwrap();
        }
    }
    assert!(tree.find(Role::Button, "Play").is_some());
}
