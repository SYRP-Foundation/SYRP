//! B3: element trees become updates.

mod common;

use common::{Field, ids, node};
use syrp_a11y::{A11yError, AnnouncementPriority, Element, ElementId, Role, State, TreeBuilder};
use syrp_error::Diagnostic;
use syrp_geom::Rect;
use syrp_peer_api::accesskit::{self, Affine, Live, NodeId, TreeId};

fn window(children: impl IntoIterator<Item = Element>) -> Element {
    Element::new(1, Role::Window)
        .with_title("Synth")
        .with_children(children)
}

fn button(id: u32) -> Element {
    Element::new(id, Role::Button).with_title(format!("Button {id}"))
}

fn focused() -> State {
    State::new().with_focusable().with_focused()
}

#[test]
fn b3_first_update_is_the_full_tree() {
    let update = TreeBuilder::new()
        .update(window([button(2), button(3)]))
        .unwrap();
    assert_eq!(ids(&update), [1, 2, 3]);
    let tree = update.tree.as_ref().unwrap();
    assert_eq!(
        (tree.root, tree.toolkit_name.as_deref()),
        (NodeId(1), Some("Syrp"))
    );
    assert_eq!((update.tree_id, update.focus), (TreeId::ROOT, NodeId(1)));
    assert_eq!(node(&update, 1).children(), [NodeId(2), NodeId(3)]);
}

#[test]
fn b3_later_updates_hold_only_what_changed() {
    let mut builder = TreeBuilder::new();
    builder.update(window([button(2), button(3)])).unwrap();
    let same = builder.update(window([button(2), button(3)])).unwrap();
    assert!(same.nodes.is_empty() && same.tree.is_none());
    let renamed = builder
        .update(window([button(2).with_title("Go"), button(3)]))
        .unwrap();
    assert_eq!(ids(&renamed), [2]);
    let added = builder.update(window([button(2).with_title("Go"), button(3), button(4)]));
    assert_eq!(ids(&added.unwrap()), [1, 4]);
    let removed = builder.update(window([button(3), button(4)])).unwrap();
    assert_eq!(ids(&removed), [1]);
}

#[test]
fn b3_activation_and_a_new_root_send_the_full_tree() {
    let mut builder = TreeBuilder::new();
    builder.update(window([button(2)])).unwrap();
    builder.activate();
    let update = builder.update(window([button(2)])).unwrap();
    assert!(update.tree.is_some() && ids(&update) == [1, 2]);
    let update = builder
        .update(Element::new(9, Role::Window).with_child(button(2)))
        .unwrap();
    assert_eq!(
        (update.tree.as_ref().unwrap().root, ids(&update)),
        (NodeId(9), vec![2, 9])
    );
}

#[test]
fn b3_names_become_label_and_description() {
    let named = |f: fn(Element) -> Element| {
        let update = TreeBuilder::new()
            .update(f(Element::new(1, Role::Button)))
            .unwrap();
        let node = node(&update, 1);
        (
            node.label().map(String::from),
            node.description().map(String::from),
        )
    };
    let some = |s: &str| Some(s.to_string());
    let all = named(|e| {
        e.with_name("n")
            .with_title("t")
            .with_description("d")
            .with_help("h")
    });
    assert_eq!(all, (some("t"), some("d h")));
    assert_eq!(
        named(|e| e.with_name("n").with_help("h")),
        (some("n"), some("h"))
    );
    assert_eq!(named(|e| e.with_description("d")), (some("d"), None));
    assert_eq!(named(|e| e), (None, None));
}

#[test]
fn b3_static_text_is_its_own_value() {
    let update = TreeBuilder::new().update(Element::new(1, Role::StaticText).with_title("Gain"));
    let update = update.unwrap();
    assert_eq!(
        (node(&update, 1).value(), node(&update, 1).label()),
        (Some("Gain"), None)
    );
}

#[test]
fn b3_bounds_are_scaled_to_physical_pixels_at_the_root() {
    let mut builder = TreeBuilder::new();
    builder.set_scale_factor(1.5);
    let bounded = button(2).with_bounds(Rect::new(10.0, 20.0, 30.0, 40.0));
    let update = builder.update(window([bounded])).unwrap();
    assert_eq!(node(&update, 1).transform(), Some(&Affine::scale(1.5)));
    let expected = accesskit::Rect::new(10.0, 20.0, 40.0, 60.0);
    assert_eq!(node(&update, 2).bounds(), Some(expected));
    builder.set_scale_factor(f64::NAN);
    assert_eq!(ids(&builder.update(window([button(2)])).unwrap()), [1, 2]);
}

#[test]
fn b3_bounds_that_are_not_finite_are_left_out() {
    let bad = button(1).with_bounds(Rect::new(f64::NAN, 0.0, 1.0, 1.0));
    let update = TreeBuilder::new().update(bad).unwrap();
    assert_eq!(node(&update, 1).bounds(), None);
}

#[test]
fn b3_ignored_elements_hand_their_children_up() {
    let ignored = State::new().with_ignored();
    let inner = Element::new(3, Role::Ignored).with_child(button(4));
    let outer = Element::new(2, Role::Group)
        .with_state(ignored)
        .with_child(inner);
    let update = TreeBuilder::new()
        .update(window([button(5), outer, button(6)]))
        .unwrap();
    assert_eq!(ids(&update), [1, 4, 5, 6]);
    assert_eq!(node(&update, 1).children(), [5, 4, 6].map(NodeId));
}

#[test]
fn b3_an_ignored_root_stays_as_a_container_syrp_choice() {
    let root = window([button(2)]).with_state(State::new().with_ignored());
    let update = TreeBuilder::new().update(root).unwrap();
    let root = node(&update, 1);
    assert_eq!(
        (root.role(), root.label()),
        (accesskit::Role::GenericContainer, None)
    );
}

#[test]
fn b3_focus_is_the_deepest_focused_element() {
    let mut builder = TreeBuilder::new();
    let group = Element::new(2, Role::Group).with_state(focused());
    let deep = group.with_child(button(3).with_state(focused()));
    let update = builder
        .update(window([deep, button(4).with_state(focused())]))
        .unwrap();
    assert_eq!(
        (update.focus, builder.focus()),
        (NodeId(3), Some(ElementId::from(3)))
    );
    let update = builder.update(window([button(4)])).unwrap();
    assert_eq!((update.focus, builder.focus()), (NodeId(1), None));
}

#[test]
fn b3_focus_of_an_ignored_element_goes_to_its_ancestor_syrp_choice() {
    let ignored = button(3).with_state(focused().with_ignored());
    let group = Element::new(2, Role::Group).with_child(ignored);
    assert_eq!(
        TreeBuilder::new().update(window([group])).unwrap().focus,
        NodeId(2)
    );
}

#[test]
fn b3_parents_clip_unless_a_child_is_accessible_offscreen() {
    let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
    let clips = |state: State, bounds| {
        let list = Element::new(1, Role::List).with_bounds(bounds);
        let update = TreeBuilder::new().update(list.with_child(button(2).with_state(state)));
        node(&update.unwrap(), 1).clips_children()
    };
    assert!(clips(State::new(), bounds));
    assert!(!clips(State::new().with_accessible_offscreen(), bounds));
    assert!(!clips(State::new(), Rect::new(0.0, 0.0, 0.0, 10.0)));
}

#[test]
fn b3_a_repeated_id_is_refused_and_changes_nothing() {
    let mut builder = TreeBuilder::new();
    builder.update(window([button(2)])).unwrap();
    let error = builder.update(window([button(3), button(3)])).unwrap_err();
    assert_eq!(error, A11yError::DuplicateElement(ElementId::from(3)));
    assert_eq!(error.code().as_str(), "SYRP-ACCESS-0050");
    assert!(
        builder
            .update(window([button(2)]))
            .unwrap()
            .nodes
            .is_empty()
    );
}

#[test]
fn b3_text_runs_keep_their_ids() {
    let field = |text| Element::new(2, Role::EditableText).with_text(Field::new(text));
    let mut builder = TreeBuilder::new();
    let first = builder.update(window([field("a\nb")])).unwrap();
    let runs = node(&first, 2).children().to_vec();
    assert!(runs.iter().all(|id| ElementId::new(id.0).is_none()));
    let longer = builder.update(window([field("a\nb\nc")])).unwrap();
    assert_eq!(node(&longer, 2).children()[..2], runs);
    assert_eq!(longer.nodes.len(), 3); // the field, its second line and its third
    let edited = builder.update(window([field("a\nB\nc")])).unwrap();
    assert_eq!(ids(&edited), [runs[1].0]);
}

#[test]
fn b3_announcements_are_live_regions() {
    let mut builder = TreeBuilder::new();
    assert!(
        builder
            .announce("lost", AnnouncementPriority::High)
            .is_none()
    );
    builder.update(window([button(2)])).unwrap();
    for (priority, live) in [
        (AnnouncementPriority::Low, Live::Polite),
        (AnnouncementPriority::Medium, Live::Polite),
        (AnnouncementPriority::High, Live::Assertive),
    ] {
        let update = builder.announce("Saved", priority).unwrap();
        let added = *node(&update, 1).children().last().unwrap();
        let message = node(&update, added.0);
        assert_eq!(
            (message.value(), message.live()),
            (Some("Saved"), Some(live))
        );
        assert_eq!(update.nodes.len(), 2);
    }
}

#[test]
fn b3_repeated_announcements_are_new_nodes_and_old_ones_go() {
    let mut builder = TreeBuilder::new();
    builder.update(window([button(2)])).unwrap();
    let mut seen = Vec::new();
    for _ in 0..6 {
        let update = builder
            .announce("Again", AnnouncementPriority::Low)
            .unwrap();
        let children = node(&update, 1).children().to_vec();
        assert!(children.len() <= 5 && !seen.contains(children.last().unwrap()));
        seen.push(*children.last().unwrap());
    }
    // They stay through ordinary updates and go when accessibility is activated again.
    let update = builder.update(window([button(2), button(3)])).unwrap();
    assert_eq!(node(&update, 1).children().len(), 6);
    builder.activate();
    assert_eq!(ids(&builder.update(window([button(2)])).unwrap()), [1, 2]);
}
