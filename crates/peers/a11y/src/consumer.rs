//! Reads trees the way a screen reader does, for tests, UI scripts and inspection.

use std::{
    collections::{HashMap, HashSet},
    fmt,
};

use accesskit_consumer::{NodeRef, Tree, TreeChangeHandler, common_filter_with_root_exception};
use syrp_geom::Rect;
use syrp_peer_api::{
    ActionRequest, TreeUpdate,
    accesskit::{Action, ActionData, NodeId, Toggled, TreeId},
};

use crate::{A11yError, Role, State};

/// The accessibility tree as assistive technology sees it, without a window system.
///
/// Feed it every update a [`TreeBuilder`](crate::TreeBuilder) or a peer gets, look elements
/// up by role and name, and send the requests it makes back to
/// [`TreeBuilder::handle`](crate::TreeBuilder::handle).
///
/// ```
/// use syrp_a11y::{A11yTree, ActionKind, Actions, Element, Role, TreeBuilder};
/// let play = Actions::new().with(ActionKind::Press, || println!("playing"));
/// let button = Element::new(2, Role::Button).with_title("Play").with_actions(play);
/// let mut builder = TreeBuilder::new();
/// let mut tree = A11yTree::new();
/// tree.apply(builder.update(Element::new(1, Role::Window).with_child(button))?)?;
///
/// let button = tree.find(Role::Button, "Play").unwrap();
/// assert!(builder.handle(button.click()).is_done());
/// # Ok::<(), syrp_a11y::A11yError>(())
/// ```
#[derive(Default)]
pub struct A11yTree {
    tree: Option<Tree>,
    /// Each node's children, to check an update before the consumer, which panics on a bad
    /// one, gets it.
    children: HashMap<NodeId, Vec<NodeId>>,
}

struct IgnoreChanges;

impl TreeChangeHandler for IgnoreChanges {
    fn node_added(&mut self, _: &NodeRef<'_>) {}
    fn node_updated(&mut self, _: &NodeRef<'_>, _: &NodeRef<'_>) {}
    fn focus_moved(&mut self, _: Option<&NodeRef<'_>>, _: Option<&NodeRef<'_>>) {}
    fn node_removed(&mut self, _: &NodeRef<'_>) {}
}

impl A11yTree {
    /// A tree with nothing in it.
    ///
    /// ```
    /// assert!(syrp_a11y::A11yTree::new().root().is_none());
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies an update. The first has to be a full tree.
    ///
    /// # Errors
    /// [`A11yError::InvalidUpdate`] if the update does not fit the tree, which then stays
    /// as it was.
    ///
    /// ```
    /// use syrp_a11y::{A11yTree, Element, Role, TreeBuilder};
    /// let mut builder = TreeBuilder::new();
    /// builder.update(Element::new(1, Role::Window))?;
    /// let second = builder.update(Element::new(1, Role::Window))?;
    /// assert!(A11yTree::new().apply(second).is_err()); // missed the full tree
    /// # Ok::<(), syrp_a11y::A11yError>(())
    /// ```
    pub fn apply(&mut self, mut update: TreeUpdate) -> Result<(), A11yError> {
        self.children = self.check(&update).map_err(A11yError::InvalidUpdate)?;
        if let Some(tree) = &update.tree {
            // As in `TreeBuilder`: the consumer can lose a new root that is not last.
            update.nodes.sort_by_key(|(id, _)| *id == tree.root);
        }
        match &mut self.tree {
            Some(tree) => tree.update_and_process_changes(update, &mut IgnoreChanges),
            None => self.tree = Some(Tree::new(update, true)),
        }
        Ok(())
    }

    /// Works out every node's children after `update`, or why it does not fit.
    fn check(&self, update: &TreeUpdate) -> Result<HashMap<NodeId, Vec<NodeId>>, &'static str> {
        if update.tree_id != TreeId::ROOT
            || update
                .nodes
                .iter()
                .any(|(_, node)| node.tree_id().is_some())
        {
            return Err("it is about a subtree, which Syrp does not use");
        }
        let old_root = self.root().map(|root| root.id());
        let root = update.tree.as_ref().map(|tree| tree.root).or(old_root);
        let root = root.ok_or("the first update has no tree information")?;
        let new: HashMap<_, _> = update.nodes.iter().map(|(id, node)| (*id, node)).collect();
        if new.len() != update.nodes.len() {
            return Err("it holds a node twice");
        }
        if old_root.is_some_and(|old| old != root) && !new.contains_key(&root) {
            return Err("it has a new root without its node");
        }

        let mut children = HashMap::new();
        let mut seen = HashSet::from([root]);
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let below = match (new.get(&id), self.children.get(&id)) {
                (Some(node), _) => node.children(),
                (None, Some(old)) => old,
                (None, None) => return Err("a child is not in the tree"),
            };
            if !below.iter().all(|child| seen.insert(*child)) {
                return Err("a node has two parents");
            }
            stack.extend(below);
            children.insert(id, below.to_vec());
        }
        if new.keys().any(|id| !children.contains_key(id)) {
            return Err("a node has no parent");
        }
        if !children.contains_key(&update.focus) {
            return Err("the focus is not in the tree");
        }
        Ok(children)
    }

    /// The root, or `None` before the first update.
    ///
    /// ```
    /// use syrp_a11y::{A11yTree, Element, Role, TreeBuilder};
    /// let mut tree = A11yTree::new();
    /// tree.apply(TreeBuilder::new().update(Element::new(1, Role::Window))?)?;
    /// assert_eq!(tree.root().and_then(|root| root.role()), Some(Role::Window));
    /// # Ok::<(), syrp_a11y::A11yError>(())
    /// ```
    #[must_use]
    pub fn root(&self) -> Option<A11yNode<'_>> {
        self.tree.as_ref().map(|tree| A11yNode(tree.state().root()))
    }

    /// The node with this id, whether or not a screen reader would show it.
    ///
    /// ```
    /// use syrp_a11y::A11yTree;
    /// use syrp_peer_api::accesskit::NodeId;
    /// assert!(A11yTree::new().node(NodeId(1)).is_none());
    /// ```
    #[must_use]
    pub fn node(&self, id: NodeId) -> Option<A11yNode<'_>> {
        let state = self.tree.as_ref()?.state();
        state.node_by_tree_local_id(id, TreeId::ROOT).map(A11yNode)
    }

    /// The nodes a screen reader shows, each before its children, the root first.
    ///
    /// ```
    /// use syrp_a11y::{A11yTree, Element, Role, State, TreeBuilder};
    /// let on = State::new().with_checkable().with_checked();
    /// let buttons = (2..5).map(|id| {
    ///     let button = Element::new(id, Role::ToggleButton);
    ///     if id == 3 { button.with_state(on) } else { button }
    /// });
    /// let mut tree = A11yTree::new();
    /// let window = Element::new(1, Role::Window).with_children(buttons);
    /// tree.apply(TreeBuilder::new().update(window)?)?;
    /// assert_eq!(tree.nodes().filter(|node| node.state().is_checked()).count(), 1);
    /// # Ok::<(), syrp_a11y::A11yError>(())
    /// ```
    pub fn nodes(&self) -> impl Iterator<Item = A11yNode<'_>> {
        let mut stack: Vec<_> = self.root().into_iter().collect();
        std::iter::from_fn(move || {
            let node = stack.pop()?;
            let from = stack.len();
            stack.extend(node.children());
            stack[from..].reverse();
            Some(node)
        })
    }

    /// The first node with this role and name. [`Role::Label`] and [`Role::StaticText`]
    /// find each other, as do [`Role::Window`] and [`Role::SplashScreen`], because
    /// assistive technology cannot tell them apart.
    ///
    /// ```
    /// use syrp_a11y::{A11yTree, Role};
    /// assert!(A11yTree::new().find(Role::Button, "Play").is_none());
    /// ```
    #[must_use]
    pub fn find(&self, role: Role, name: &str) -> Option<A11yNode<'_>> {
        let role = Role::from_accesskit(role.to_accesskit());
        self.nodes()
            .find(|node| node.role() == role && node.name().as_deref() == Some(name))
    }

    /// The node with the focus: the root if no element has it.
    ///
    /// ```
    /// assert!(syrp_a11y::A11yTree::new().focused().is_none());
    /// ```
    #[must_use]
    pub fn focused(&self) -> Option<A11yNode<'_>> {
        self.tree
            .as_ref()
            .map(|tree| A11yNode(tree.state().focus_in_tree()))
    }

    /// The children of a node that a screen reader shows, in order. Empty if the node is
    /// not in the tree.
    ///
    /// ```
    /// use syrp_a11y::A11yTree;
    /// use syrp_peer_api::accesskit::NodeId;
    /// assert_eq!(A11yTree::new().children(NodeId(1)).count(), 0);
    /// ```
    pub fn children(&self, id: NodeId) -> impl Iterator<Item = A11yNode<'_>> {
        self.node(id).into_iter().flat_map(A11yNode::children)
    }
}

impl fmt::Debug for A11yTree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.nodes()).finish()
    }
}

/// One node of an [`A11yTree`].
///
/// ```
/// use syrp_a11y::{A11yTree, Element, Role, TreeBuilder};
/// let mut tree = A11yTree::new();
/// let window = Element::new(1, Role::Window).with_title("Synth").with_help("Makes sounds");
/// tree.apply(TreeBuilder::new().update(window)?)?;
/// let root = tree.root().unwrap();
/// assert_eq!(root.name().as_deref(), Some("Synth"));
/// assert_eq!(root.description().as_deref(), Some("Makes sounds"));
/// assert!(root.parent().is_none());
/// # Ok::<(), syrp_a11y::A11yError>(())
/// ```
#[derive(Clone, Copy)]
pub struct A11yNode<'a>(NodeRef<'a>);

impl<'a> A11yNode<'a> {
    /// The node's id: its element's [`ElementId`](crate::ElementId) as a number.
    ///
    /// ```
    /// # fn f(node: syrp_a11y::A11yNode<'_>) {
    /// let _: syrp_peer_api::accesskit::NodeId = node.id();
    /// # }
    /// ```
    #[must_use]
    pub fn id(self) -> NodeId {
        self.0.locate().0
    }

    /// The role, or `None` if the AccessKit role stands for no [`Role`].
    ///
    /// ```
    /// # fn f(node: syrp_a11y::A11yNode<'_>) {
    /// let _: Option<syrp_a11y::Role> = node.role();
    /// # }
    /// ```
    #[must_use]
    pub fn role(self) -> Option<Role> {
        Role::from_accesskit(self.0.role())
    }

    /// What the screen reader calls it. For static text, the text.
    ///
    /// ```
    /// # fn f(node: syrp_a11y::A11yNode<'_>) {
    /// let _: Option<String> = node.name();
    /// # }
    /// ```
    #[must_use]
    pub fn name(self) -> Option<String> {
        if self.0.label_comes_from_value() {
            self.0.value()
        } else {
            self.0.label()
        }
    }

    /// The description, with the help text after it.
    ///
    /// ```
    /// # fn f(node: syrp_a11y::A11yNode<'_>) {
    /// let _: Option<String> = node.description();
    /// # }
    /// ```
    #[must_use]
    pub fn description(self) -> Option<String> {
        self.0.description()
    }

    /// The value as text. A multi-line input has none; it is read piece by piece.
    ///
    /// ```
    /// # fn f(node: syrp_a11y::A11yNode<'_>) {
    /// let _: Option<String> = node.value();
    /// # }
    /// ```
    #[must_use]
    pub fn value(self) -> Option<String> {
        self.0.value()
    }

    /// The value as a number.
    ///
    /// ```
    /// # fn f(node: syrp_a11y::A11yNode<'_>) {
    /// let _: Option<f64> = node.number();
    /// # }
    /// ```
    #[must_use]
    pub fn number(self) -> Option<f64> {
        self.0.numeric_value()
    }

    /// The bounds in physical pixels from the top left of the peer.
    ///
    /// ```
    /// # fn f(node: syrp_a11y::A11yNode<'_>) {
    /// let _: Option<syrp_geom::Rect<f64>> = node.bounds();
    /// # }
    /// ```
    #[must_use]
    pub fn bounds(self) -> Option<Rect<f64>> {
        self.0
            .bounding_box()
            .map(|b| Rect::from_ltrb(b.x0, b.y0, b.x1, b.y1))
    }

    /// The state, as far as the tree tells: whether an element is ignored or accessible
    /// offscreen is not in it, and checked, expanded and selected elements count as
    /// checkable, expandable and selectable.
    ///
    /// ```
    /// # fn f(node: syrp_a11y::A11yNode<'_>) {
    /// let _: bool = node.state().is_checked();
    /// # }
    /// ```
    #[must_use]
    pub fn state(self) -> State {
        let set = |on: bool, state: State, with: fn(State) -> State| {
            if on { with(state) } else { state }
        };
        let node = self.0.data();
        let state = set(
            node.toggled().is_some(),
            State::new(),
            State::with_checkable,
        );
        let state = set(
            node.toggled() == Some(Toggled::True),
            state,
            State::with_checked,
        );
        let state = set(node.is_expanded().is_some(), state, State::with_expandable);
        let state = set(
            node.is_expanded() == Some(true),
            state,
            State::with_expanded,
        );
        let state = set(
            node.is_expanded() == Some(false),
            state,
            State::with_collapsed,
        );
        let state = set(node.is_selected().is_some(), state, State::with_selectable);
        let state = set(
            node.is_selected() == Some(true),
            state,
            State::with_selected,
        );
        let state = set(
            node.is_multiselectable(),
            state,
            State::with_multi_selectable,
        );
        let state = set(self.supports(Action::Focus), state, State::with_focusable);
        set(self.0.is_focused(), state, State::with_focused)
    }

    /// Whether the node offers an action.
    ///
    /// ```
    /// # fn f(node: syrp_a11y::A11yNode<'_>) {
    /// let _ = node.supports(syrp_peer_api::accesskit::Action::Click);
    /// # }
    /// ```
    #[must_use]
    pub fn supports(self, action: Action) -> bool {
        self.0.data().supports_action(action)
    }

    /// The children a screen reader shows, in order.
    ///
    /// ```
    /// # fn f(node: syrp_a11y::A11yNode<'_>) {
    /// let names: Vec<_> = node.children().map(|child| child.name()).collect();
    /// # }
    /// ```
    pub fn children(self) -> impl Iterator<Item = A11yNode<'a>> + use<'a> {
        self.0
            .filtered_children(common_filter_with_root_exception)
            .map(A11yNode)
    }

    /// The parent a screen reader shows.
    ///
    /// ```
    /// # fn f(node: syrp_a11y::A11yNode<'_>) {
    /// let _ = node.parent();
    /// # }
    /// ```
    #[must_use]
    pub fn parent(self) -> Option<A11yNode<'a>> {
        self.0
            .filtered_parent(&common_filter_with_root_exception)
            .map(A11yNode)
    }

    /// The node as AccessKit has it, for properties without an accessor here.
    ///
    /// ```
    /// # fn f(node: syrp_a11y::A11yNode<'_>) {
    /// let _ = node.data().row_index();
    /// # }
    /// ```
    #[must_use]
    pub fn data(self) -> &'a syrp_peer_api::accesskit::Node {
        self.0.data()
    }

    /// A request for any action on this node.
    ///
    /// ```
    /// # fn f(node: syrp_a11y::A11yNode<'_>) {
    /// use syrp_peer_api::accesskit::{Action, ActionData};
    /// let _ = node.request(Action::SetValue, Some(ActionData::NumericValue(0.5)));
    /// # }
    /// ```
    #[must_use]
    pub fn request(self, action: Action, data: Option<ActionData>) -> ActionRequest {
        ActionRequest {
            action,
            target_tree: TreeId::ROOT,
            target_node: self.id(),
            data,
        }
    }

    /// A request to press or toggle this node.
    ///
    /// ```
    /// # fn f(node: syrp_a11y::A11yNode<'_>, builder: &mut syrp_a11y::TreeBuilder) {
    /// assert!(builder.handle(node.click()).is_done());
    /// # }
    /// ```
    #[must_use]
    pub fn click(self) -> ActionRequest {
        self.request(Action::Click, None)
    }

    /// A request to give this node the focus.
    ///
    /// ```
    /// # fn f(node: syrp_a11y::A11yNode<'_>, builder: &mut syrp_a11y::TreeBuilder) {
    /// assert!(builder.handle(node.focus()).is_done());
    /// # }
    /// ```
    #[must_use]
    pub fn focus(self) -> ActionRequest {
        self.request(Action::Focus, None)
    }

    /// A request to replace this node's value or text.
    ///
    /// ```
    /// # fn f(node: syrp_a11y::A11yNode<'_>, builder: &mut syrp_a11y::TreeBuilder) {
    /// assert!(builder.handle(node.set_value("Lead")).is_done());
    /// # }
    /// ```
    #[must_use]
    pub fn set_value(self, text: &str) -> ActionRequest {
        self.request(Action::SetValue, Some(ActionData::Value(text.into())))
    }
}

impl fmt::Debug for A11yNode<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("A11yNode")
            .field("id", &self.id())
            .field("role", &self.0.role())
            .field("name", &self.name())
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
}
