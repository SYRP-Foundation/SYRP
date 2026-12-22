//! B7: random trees and edits. Applying every update in turn gives the same tree as
//! building the last one from nothing.

mod common;

use common::Field;
use proptest::prelude::*;
use syrp_a11y::{A11yTree, AnnouncementPriority, Element, Handled, Role, State, TreeBuilder};
use syrp_geom::Rect;
use syrp_peer_api::accesskit::{Action, ActionData, Node, NodeId, TextPosition};

/// One element of a random tree. Its parent is one of those before it.
#[derive(Clone, Debug)]
struct Spec {
    id: u32,
    parent: usize,
    role: usize,
    title: u8,
    flags: u8,
    text: Option<String>,
}

fn specs() -> impl Strategy<Value = Vec<Spec>> {
    let ids = Just((1..=12u32).collect::<Vec<_>>()).prop_shuffle();
    let text = proptest::option::weighted(0.3, "[ab \n\u{301}\u{5d0}]{0,12}");
    let rest = (
        any::<usize>(),
        0..Role::ALL.len(),
        0..3u8,
        any::<u8>(),
        text,
    );
    // Often keep the ids in order, so that the root and many parents stay the same.
    let ids = prop_oneof![Just((1..=12u32).collect::<Vec<_>>()), ids];
    (ids, proptest::collection::vec(rest, 1..12)).prop_map(|(ids, rest)| {
        let specs = ids.into_iter().zip(rest);
        specs
            .map(|(id, (parent, role, title, flags, text))| Spec {
                id,
                parent,
                role,
                title,
                flags,
                text,
            })
            .collect()
    })
}

fn element(specs: &[Spec], index: usize) -> Element {
    let spec = &specs[index];
    let mut state = State::new();
    if spec.flags & 3 == 3 {
        state = state.with_ignored();
    }
    if spec.flags & 12 == 12 {
        state = state.with_focusable().with_focused();
    }
    if spec.flags & 16 == 16 {
        state = state.with_checkable();
    }
    let left = f64::from(spec.flags & 32);
    let mut element = Element::new(spec.id, Role::ALL[spec.role])
        .with_title("x".repeat(spec.title.into()))
        .with_bounds(Rect::new(left, 0.0, 20.0, 20.0))
        .with_state(state);
    if let Some(text) = &spec.text {
        let width = (spec.flags & 64 == 64).then_some(4);
        element = element.with_text(Field {
            width,
            ..Field::new(text)
        });
    }
    let children = (index + 1..specs.len()).filter(|&i| specs[i].parent % i == index);
    element.with_children(children.map(|i| self::element(specs, i)))
}

/// Everything about a node and those below it. Text runs, whose ids depend on history, are
/// named by their place among their siblings.
fn dump(tree: &A11yTree, id: NodeId, place: usize, out: &mut Vec<(usize, u64, Node)>) {
    let node = tree.node(id).unwrap().data();
    let name = |id: NodeId| match id.0 >> 63 {
        0 => id,
        _ => NodeId(node.children().iter().position(|c| *c == id).unwrap_or(0) as u64),
    };
    let mut plain = node.clone();
    plain.clear_children();
    let linked = (
        node.previous_on_line().is_some(),
        node.next_on_line().is_some(),
    );
    plain.clear_previous_on_line();
    plain.clear_next_on_line();
    if let Some(selection) = node.text_selection() {
        let at = |p: TextPosition| TextPosition {
            node: name(p.node),
            ..p
        };
        let mut selection = *selection;
        (selection.anchor, selection.focus) = (at(selection.anchor), at(selection.focus));
        plain.set_text_selection(selection);
    }
    let links = usize::from(linked.0) + 2 * usize::from(linked.1);
    out.push((
        links,
        if id.0 >> 63 == 0 { id.0 } else { place as u64 },
        plain,
    ));
    for (place, child) in node.children().iter().enumerate() {
        dump(tree, *child, place, out);
    }
}

fn whole(tree: &A11yTree) -> (Vec<(usize, u64, Node)>, NodeId) {
    let mut out = Vec::new();
    dump(tree, tree.root().unwrap().id(), 0, &mut out);
    (out, tree.focused().unwrap().id())
}

const ACTIONS: [Action; 8] = [
    Action::Click,
    Action::Focus,
    Action::Expand,
    Action::ScrollIntoView,
    Action::SetValue,
    Action::ReplaceSelectedText,
    Action::SetTextSelection,
    Action::Increment,
];

proptest! {
    #[test]
    fn b7_updates_add_up_to_a_full_rebuild(
        edits in proptest::collection::vec(specs(), 1..8),
        activate in any::<u8>(),
    ) {
        let mut builder = TreeBuilder::new();
        let mut tree = A11yTree::new();
        for (i, specs) in edits.iter().enumerate() {
            if activate >> i & 1 == 1 {
                builder.activate();
            }
            tree.apply(builder.update(element(specs, 0)).unwrap()).unwrap();
            let mut fresh = A11yTree::new();
            fresh.apply(TreeBuilder::new().update(element(specs, 0)).unwrap()).unwrap();
            prop_assert_eq!(whole(&tree), whole(&fresh));
        }
    }

    #[test]
    fn b7_the_same_tree_again_changes_nothing(specs in specs()) {
        let mut builder = TreeBuilder::new();
        builder.update(element(&specs, 0)).unwrap();
        prop_assert!(builder.update(element(&specs, 0)).unwrap().nodes.is_empty());
    }

    #[test]
    fn b7_announcements_and_requests_never_break_the_tree(
        edits in proptest::collection::vec((specs(), 0..14u64, 0..ACTIONS.len()), 1..8),
    ) {
        let mut builder = TreeBuilder::new();
        let mut tree = A11yTree::new();
        for (specs, target, action) in edits {
            tree.apply(builder.update(element(&specs, 0)).unwrap()).unwrap();
            let there = tree.node(NodeId(target)).map(|node| node.supports(ACTIONS[action]));
            let data = Some(ActionData::Value("b".into()));
            let handled = builder.handle(common::request(target, ACTIONS[action], data));
            prop_assert_eq!(handled == Handled::NotFound, there.is_none());
            if there == Some(false) {
                prop_assert_eq!(handled, Handled::Unsupported);
            }
            let update = builder.announce("Done", AnnouncementPriority::Low).unwrap();
            tree.apply(update).unwrap();
        }
    }
}
