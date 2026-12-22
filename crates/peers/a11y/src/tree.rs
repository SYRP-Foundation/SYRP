//! Turns element trees into AccessKit updates.

use std::collections::{HashMap, HashSet, VecDeque};

use syrp_geom::Rect;
use syrp_peer_api::{
    TreeUpdate,
    accesskit::{self, Affine, Live, Node, NodeId, TextSelection, TreeId, TreeInfo},
};

use crate::{
    A11yError, Actions, Element, ElementId, Role, State, TableInterface,
    element::Interfaces,
    routing::ACTIONS,
    text::{self, TextMap},
};

/// How many announcements stay in the tree, so that a screen reader still finds the text
/// of one when it asks for it after another was posted.
const KEPT_ANNOUNCEMENTS: usize = 4;

/// How urgent an announcement is.
///
/// ```
/// use syrp_a11y::AnnouncementPriority;
/// use syrp_peer_api::accesskit::Live;
/// assert_eq!(AnnouncementPriority::Low.to_live(), Live::Polite);
/// assert_eq!(AnnouncementPriority::High.to_live(), Live::Assertive);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AnnouncementPriority {
    /// Read when the screen reader is free.
    Low,
    /// Read when the screen reader is free: AccessKit has no level between the other two.
    #[default]
    Medium,
    /// Interrupts what is being read.
    High,
}

impl AnnouncementPriority {
    /// The live-region politeness an announcement is given.
    ///
    /// ```
    /// use syrp_a11y::AnnouncementPriority;
    /// use syrp_peer_api::accesskit::Live;
    /// assert_eq!(AnnouncementPriority::Medium.to_live(), Live::Polite);
    /// ```
    #[must_use]
    pub const fn to_live(self) -> Live {
        match self {
            Self::Low | Self::Medium => Live::Polite,
            Self::High => Live::Assertive,
        }
    }
}

/// Keeps the last element tree and turns the next one into an update for
/// [`Peer::update_accessibility`](syrp_peer_api::Peer::update_accessibility).
///
/// Call [`TreeBuilder::activate`] on
/// [`Event::AccessibilityActivated`](syrp_peer_api::Event::AccessibilityActivated), send
/// what [`TreeBuilder::update`] returns, and from then on update whenever something
/// changed.
///
/// ```
/// use syrp_a11y::{Element, Role, TreeBuilder};
/// let window = |label: &str| {
///     Element::new(1, Role::Window)
///         .with_child(Element::new(2, Role::Button).with_title(label))
///         .with_child(Element::new(3, Role::Button).with_title("Stop"))
/// };
/// let mut builder = TreeBuilder::new();
/// let first = builder.update(window("Play"))?;
/// assert!(first.tree.is_some() && first.nodes.len() == 3);
/// let next = builder.update(window("Pause"))?;
/// assert!(next.tree.is_none() && next.nodes.len() == 1); // only the button that changed
/// # Ok::<(), syrp_a11y::A11yError>(())
/// ```
#[doc(alias = "AccessibilityHandler")]
#[derive(Debug)]
pub struct TreeBuilder {
    scale: f64,
    /// Whether the receiver has the tree in `nodes`.
    synced: bool,
    root: Option<NodeId>,
    /// The nodes as last sent, the root without the announcements.
    nodes: HashMap<NodeId, Node>,
    pub(crate) entries: HashMap<NodeId, Entry>,
    /// The text runs of each element, kept so that a run's id is stable.
    pub(crate) runs: HashMap<ElementId, Vec<NodeId>>,
    pub(crate) announcements: VecDeque<(NodeId, Node)>,
    next_reserved: u64,
    pub(crate) focus: Option<ElementId>,
    /// The element whose state last said that it is focused.
    flagged: Option<ElementId>,
}

/// What the builder keeps of an element in the tree, to route actions to it.
pub(crate) struct Entry {
    pub(crate) state: State,
    pub(crate) actions: Actions,
    pub(crate) interfaces: Interfaces,
    pub(crate) text: TextMap,
    /// The table whose cell this is.
    pub(crate) table: Option<ElementId>,
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Entry")
            .field("state", &self.state)
            .field("actions", &self.actions)
            .finish_non_exhaustive()
    }
}

/// One pass over an element tree.
struct Pass<'a> {
    nodes: HashMap<NodeId, Node>,
    entries: HashMap<NodeId, Entry>,
    runs: HashMap<ElementId, Vec<NodeId>>,
    old_runs: &'a HashMap<ElementId, Vec<NodeId>>,
    next_reserved: u64,
    /// The deepest element that says it is focused, and its depth.
    focused: Option<(usize, ElementId)>,
    /// Which elements each element shows and hides.
    disclosed: Vec<(NodeId, Vec<ElementId>)>,
}

/// Where in the tree an element is.
#[derive(Clone, Copy)]
struct Place<'a> {
    depth: usize,
    /// The nearest ancestor that is in the tree.
    parent: Option<ElementId>,
    table: Option<(ElementId, &'a dyn TableInterface)>,
}

/// The nodes an element put in its parent's list of children.
#[derive(Default)]
struct Placed {
    ids: Vec<NodeId>,
    /// Whether one of them is to stay reachable outside the parent's bounds.
    offscreen: bool,
}

impl Default for TreeBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl TreeBuilder {
    /// A builder with no tree and a scale factor of 1.
    ///
    /// ```
    /// assert_eq!(syrp_a11y::TreeBuilder::new().focus(), None);
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self {
            scale: 1.0,
            synced: false,
            root: None,
            nodes: HashMap::new(),
            entries: HashMap::new(),
            runs: HashMap::new(),
            announcements: VecDeque::new(),
            next_reserved: ElementId::RESERVED,
            focus: None,
            flagged: None,
        }
    }

    /// Makes the next update a full tree. Call it each time accessibility is activated.
    ///
    /// ```
    /// use syrp_a11y::{Element, Role, TreeBuilder};
    /// let mut builder = TreeBuilder::new();
    /// builder.update(Element::new(1, Role::Window))?;
    /// builder.activate();
    /// assert!(builder.update(Element::new(1, Role::Window))?.tree.is_some());
    /// # Ok::<(), syrp_a11y::A11yError>(())
    /// ```
    pub fn activate(&mut self) {
        self.synced = false;
        self.announcements.clear();
    }

    /// Sets how many physical pixels a logical unit is, as the peer reports it. AccessKit
    /// works in physical pixels, so the next update scales the tree. A factor that is not
    /// finite and positive counts as 1.
    ///
    /// ```
    /// use syrp_a11y::{Element, Role, TreeBuilder};
    /// use syrp_peer_api::accesskit::Affine;
    /// let mut builder = TreeBuilder::new();
    /// builder.set_scale_factor(2.0);
    /// let update = builder.update(Element::new(1, Role::Window))?;
    /// assert_eq!(update.nodes[0].1.transform(), Some(&Affine::scale(2.0)));
    /// # Ok::<(), syrp_a11y::A11yError>(())
    /// ```
    pub fn set_scale_factor(&mut self, scale: f64) {
        self.scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
    }

    /// The element that had the focus in the last update, or was given it by assistive
    /// technology since. `None` if only the window as a whole has it.
    ///
    /// ```
    /// use syrp_a11y::{Element, ElementId, Role, State, TreeBuilder};
    /// let mut builder = TreeBuilder::new();
    /// let state = State::new().with_focusable().with_focused();
    /// let button = Element::new(2, Role::Button).with_state(state);
    /// builder.update(Element::new(1, Role::Window).with_child(button))?;
    /// assert_eq!(builder.focus(), Some(ElementId::from(2)));
    /// # Ok::<(), syrp_a11y::A11yError>(())
    /// ```
    #[doc(alias = "getChildFocus")]
    #[must_use]
    pub fn focus(&self) -> Option<ElementId> {
        self.focus
    }

    /// Takes the element tree as it is now and returns what changed since the last update:
    /// the nodes that are new, differ or have other children, and the focus. The first
    /// update, the first after [`TreeBuilder::activate`] and one with another root element
    /// hold the full tree.
    ///
    /// Ignored elements are left out, and their children move up to the nearest ancestor
    /// that is not. An ignored root stays, as a container without a name.
    ///
    /// The focus goes to the deepest element whose state is focused, or, if that one is
    /// ignored, its nearest ancestor that is not. Focus given by assistive technology holds
    /// until another element's state says that it is focused.
    ///
    /// # Errors
    /// [`A11yError::DuplicateElement`] if two elements share an id. The builder then keeps
    /// its last tree.
    ///
    /// ```
    /// use syrp_a11y::{A11yError, Element, ElementId, Role, TreeBuilder};
    /// let twice = Element::new(1, Role::Window).with_child(Element::new(1, Role::Button));
    /// let error = TreeBuilder::new().update(twice).unwrap_err();
    /// assert_eq!(error, A11yError::DuplicateElement(ElementId::from(1)));
    /// ```
    pub fn update(&mut self, root: Element) -> Result<TreeUpdate, A11yError> {
        check_ids(&root)?;
        let root_id = root.id.node();
        let mut pass = Pass {
            nodes: HashMap::new(),
            entries: HashMap::new(),
            runs: HashMap::new(),
            old_runs: &self.runs,
            next_reserved: self.next_reserved,
            focused: None,
            disclosed: Vec::new(),
        };
        pass.element(
            root,
            Place {
                depth: 0,
                parent: None,
                table: None,
            },
        );
        pass.link_disclosed();
        if let Some(node) = pass.nodes.get_mut(&root_id)
            && self.scale != 1.0
        {
            node.set_transform(Affine::scale(self.scale));
        }
        let Pass {
            nodes,
            entries,
            runs,
            next_reserved,
            focused,
            ..
        } = pass;

        let flagged = focused.map(|(_, id)| id);
        let kept = self
            .focus
            .filter(|id| flagged == self.flagged && entries.contains_key(&id.node()));
        self.focus = kept.or(flagged);
        self.flagged = flagged;

        let full = !self.synced || self.root != Some(root_id);
        let changed = nodes
            .iter()
            .filter(|(id, node)| full || self.nodes.get(id) != Some(node));
        let changed: Vec<_> = changed.map(|(id, node)| (*id, node.clone())).collect();
        self.root = Some(root_id);
        self.nodes = nodes;
        self.entries = entries;
        self.runs = runs;
        self.next_reserved = next_reserved;
        self.synced = true;
        Ok(self.send(changed, full))
    }

    /// Has a message read out, and returns the update that does it, or `None` if there is
    /// no tree to add it to because assistive technology is not active.
    ///
    /// The message becomes a live region under the root, which stays until a few more
    /// were posted.
    ///
    /// ```
    /// use syrp_a11y::{AnnouncementPriority, Element, Role, TreeBuilder};
    /// let mut builder = TreeBuilder::new();
    /// assert!(builder.announce("Saved", AnnouncementPriority::Low).is_none());
    /// builder.update(Element::new(1, Role::Window))?;
    /// let update = builder.announce("Saved", AnnouncementPriority::Low).unwrap();
    /// assert!(update.nodes.iter().any(|(_, node)| node.value() == Some("Saved")));
    /// # Ok::<(), syrp_a11y::A11yError>(())
    /// ```
    #[doc(alias = "postAnnouncement")]
    pub fn announce(
        &mut self,
        text: impl Into<String>,
        priority: AnnouncementPriority,
    ) -> Option<TreeUpdate> {
        let root = self.root.filter(|_| self.synced)?;
        // A new node each time, so that the same text is read out again.
        let id = NodeId(self.next_reserved);
        self.next_reserved += 1;
        let mut node = Node::new(accesskit::Role::Label);
        node.set_value(text.into());
        node.set_live(priority.to_live());
        self.announcements.push_back((id, node.clone()));
        if self.announcements.len() > KEPT_ANNOUNCEMENTS {
            self.announcements.pop_front();
        }
        let root_node = self.nodes.get(&root)?.clone();
        Some(self.send(vec![(root, root_node), (id, node)], false))
    }

    /// Wraps up nodes, adding the announcements to the root's children.
    fn send(&self, mut nodes: Vec<(NodeId, Node)>, full: bool) -> TreeUpdate {
        let root = self.root.unwrap_or(NodeId(0));
        if let Some((_, node)) = nodes.iter_mut().find(|(id, _)| *id == root) {
            for (id, _) in &self.announcements {
                node.push_child(*id);
            }
        }
        if full {
            nodes.extend(self.announcements.iter().cloned());
        }
        // The root goes last: accesskit_consumer 0.39 drops a new root that used to be below
        // a node which comes after it, and then panics.
        nodes.sort_by_key(|(id, _)| (*id == root, id.0));
        TreeUpdate {
            nodes,
            tree: full.then(|| TreeInfo {
                root,
                toolkit_name: Some("Syrp".into()),
                toolkit_version: Some(env!("CARGO_PKG_VERSION").into()),
            }),
            tree_id: TreeId::ROOT,
            focus: self.focus.map_or(root, ElementId::node),
        }
    }
}

/// Fails if an id is in the tree twice.
fn check_ids(root: &Element) -> Result<(), A11yError> {
    let mut seen = HashSet::new();
    let mut stack = vec![root];
    while let Some(element) = stack.pop() {
        if !seen.insert(element.id) {
            return Err(A11yError::DuplicateElement(element.id));
        }
        stack.extend(&element.children);
    }
    Ok(())
}

impl Pass<'_> {
    fn element(&mut self, mut element: Element, place: Place<'_>) -> Placed {
        let is_root = place.depth == 0;
        let ignored = element.is_ignored();
        let exposed = is_root || !ignored;
        let id = element.id;

        if element.state.is_focused()
            && self.focused.is_none_or(|(depth, _)| place.depth > depth)
            && let Some(target) = if exposed { Some(id) } else { place.parent }
        {
            self.focused = Some((place.depth, target));
        }

        let children = std::mem::take(&mut element.children);
        let below = Place {
            depth: place.depth + 1,
            parent: if exposed { Some(id) } else { place.parent },
            table: match &element.interfaces.table {
                Some(table) if exposed => Some((id, &**table)),
                _ => place.table,
            },
        };
        let mut placed = Placed::default();
        for child in children {
            let child = self.element(child, below);
            placed.ids.extend(child.ids);
            placed.offscreen |= child.offscreen;
        }
        if !exposed {
            return placed;
        }

        let node_id = id.node();
        let mut node = if ignored {
            Node::new(accesskit::Role::GenericContainer)
        } else {
            named_node(&element)
        };
        element.state.apply(&mut node);
        if let Some(bounds) = finite(element.bounds) {
            node.set_bounds(to_accesskit(bounds));
            if !bounds.is_empty() && !placed.offscreen {
                node.set_clips_children();
            }
        }
        let table = place.table.map(|(_, table)| table);
        let text = self.interfaces(&element, &mut node, &mut placed.ids, table);
        self.header_titles(&element);
        node.set_children(placed.ids);

        let entry = Entry {
            state: element.state,
            actions: element.actions,
            interfaces: element.interfaces,
            text,
            table: place
                .table
                .filter(|(_, t)| t.cell_rows(id).is_some())
                .map(|(id, _)| id),
        };
        for action in ACTIONS {
            if entry.supports(action) {
                node.add_action(action);
            }
        }
        self.nodes.insert(node_id, node);
        self.entries.insert(node_id, entry);
        Placed {
            ids: vec![node_id],
            offscreen: element.state.is_accessible_offscreen(),
        }
    }

    /// Copies what the element's interfaces answer into its node.
    fn interfaces(
        &mut self,
        element: &Element,
        node: &mut Node,
        children: &mut Vec<NodeId>,
        table: Option<&dyn TableInterface>,
    ) -> TextMap {
        let Interfaces {
            value,
            text,
            table: own_table,
            cell,
        } = &element.interfaces;
        if let Some(value) = value {
            if let Some(text) = value.value_text() {
                node.set_value(text);
            }
            if let Some(number) = value.number() {
                node.set_numeric_value(number);
            }
            if let Some(range) = value.range() {
                node.set_min_numeric_value(range.min());
                node.set_max_numeric_value(range.max());
                if range.step() > 0.0 {
                    node.set_numeric_value_step(range.step());
                }
            }
            if value.is_read_only() {
                node.set_read_only();
            }
        }

        let mut map = TextMap::default();
        if let Some(text) = text {
            if text.is_read_only() {
                node.set_read_only();
            } else {
                node.clear_read_only();
            }
            if has_text_runs(node.role()) {
                let ids = self.runs.entry(element.id).or_default();
                ids.extend(self.old_runs.get(&element.id).into_iter().flatten());
                let next = &mut self.next_reserved;
                let (runs, runs_map) = text::runs(&**text, |index| {
                    if index == ids.len() {
                        ids.push(NodeId(*next));
                        *next += 1;
                    }
                    ids[index]
                });
                node.clear_value();
                if let Some(selection) = selection(&**text, &runs_map) {
                    node.set_text_selection(selection);
                }
                children.extend(runs.iter().map(|(id, _)| *id));
                self.nodes.extend(runs);
                map = runs_map;
            } else {
                node.set_value(text::shown(&**text));
            }
        }

        if let Some(table) = own_table {
            node.set_row_count(table.row_count());
            node.set_column_count(table.column_count());
        }
        let own_rows = cell.as_ref().and_then(|cell| cell.rows());
        let own_columns = cell.as_ref().and_then(|cell| cell.columns());
        if let Some(rows) = own_rows.or_else(|| table?.cell_rows(element.id)) {
            node.set_row_index(rows.start);
            node.set_row_span(rows.len());
        } else if let Some(row) = table.and_then(|table| table.row_index(element.id)) {
            node.set_row_index(row);
        }
        if let Some(columns) = own_columns.or_else(|| table?.cell_columns(element.id)) {
            node.set_column_index(columns.start);
            node.set_column_span(columns.len());
        }
        if let Some(cell) = cell {
            node.set_level(cell.disclosure_level());
            self.disclosed
                .push((element.id.node(), cell.disclosed_rows()));
        }
        map
    }

    /// Tells the children of a table's header which column each is the title of.
    fn header_titles(&mut self, element: &Element) {
        let header = element
            .interfaces
            .table
            .as_ref()
            .and_then(|table| table.header());
        let Some(header) = header.and_then(|id| self.nodes.get(&id.node())) else {
            return;
        };
        for (column, title) in header.children().to_vec().into_iter().enumerate() {
            if let Some(node) = self.nodes.get_mut(&title) {
                node.set_column_index(column);
                if node.role() == accesskit::Role::Cell {
                    node.set_role(accesskit::Role::ColumnHeader);
                }
            }
        }
    }

    /// Links rows to the ones they show and hide, now that it is known which are there.
    fn link_disclosed(&mut self) {
        for (id, rows) in std::mem::take(&mut self.disclosed) {
            let rows = rows.into_iter().map(ElementId::node);
            let rows: Vec<_> = rows.filter(|row| self.entries.contains_key(row)).collect();
            if let Some(node) = self.nodes.get_mut(&id).filter(|_| !rows.is_empty()) {
                node.set_controls(rows);
            }
        }
    }
}

/// A node with the element's role and names. The label is the title, else the name, else
/// the description.
fn named_node(element: &Element) -> Node {
    let mut node = Node::new(node_role(element));
    let Element {
        name,
        title,
        description,
        help,
        ..
    } = element;
    let label = [title, name, description]
        .into_iter()
        .find(|s| !s.is_empty());
    if let Some(label) = label {
        // AccessKit reads a label's own text from its value.
        if node.role() == accesskit::Role::Label {
            node.set_value(label.as_str());
        } else {
            node.set_label(label.as_str());
        }
    }
    // The adapters do not read tooltips out, so the help follows the description.
    let is_label = label.is_some_and(|label| std::ptr::eq(label, description));
    let parts = [if is_label { "" } else { description }, help];
    let parts: Vec<_> = parts.into_iter().filter(|s| !s.is_empty()).collect();
    if !parts.is_empty() {
        node.set_description(parts.join(" "));
    }
    if !help.is_empty() {
        node.set_tooltip(help.as_str());
    }
    node
}

/// The element's AccessKit role, refined by what its text is like.
fn node_role(element: &Element) -> accesskit::Role {
    match (element.role, &element.interfaces.text) {
        (Role::EditableText, Some(text)) if text.is_protected() => accesskit::Role::PasswordInput,
        (Role::EditableText, Some(text)) if text.is_multi_line() => {
            accesskit::Role::MultilineTextInput
        }
        (Role::ComboBox, Some(text)) if !text.is_read_only() => accesskit::Role::EditableComboBox,
        (role, _) => role.to_accesskit(),
    }
}

/// Whether AccessKit reads this role's text from text runs.
fn has_text_runs(role: accesskit::Role) -> bool {
    use accesskit::Role as A;
    matches!(
        role,
        A::Label | A::TextInput | A::MultilineTextInput | A::PasswordInput | A::EditableComboBox
    )
}

/// The selection as AccessKit has it: from where it started to where it was dragged.
fn selection(text: &dyn crate::TextInterface, map: &TextMap) -> Option<TextSelection> {
    let range = text.selection();
    let end = range.end.max(range.start);
    let backwards = range.start < end && text.caret() == Some(range.start);
    let (anchor, focus) = if backwards {
        (end, range.start)
    } else {
        (range.start, end)
    };
    Some(TextSelection {
        anchor: map.position(anchor)?,
        focus: map.position(focus)?,
    })
}

/// Drops bounds that are not finite.
pub(crate) fn finite(bounds: Option<Rect<f64>>) -> Option<Rect<f64>> {
    bounds.filter(|b| {
        [b.x(), b.y(), b.width(), b.height()]
            .into_iter()
            .all(f64::is_finite)
    })
}

pub(crate) fn to_accesskit(r: Rect<f64>) -> accesskit::Rect {
    accesskit::Rect::new(r.x(), r.y(), r.right(), r.bottom())
}
