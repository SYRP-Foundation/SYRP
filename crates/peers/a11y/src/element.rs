//! The description of one accessible element and its children.

use std::fmt;

use syrp_geom::Rect;
use syrp_peer_api::accesskit::NodeId;

use crate::{Actions, CellInterface, Role, State, TableInterface, TextInterface, ValueInterface};

/// Names one element for its whole lifetime. The id becomes the element's AccessKit node
/// id unchanged; ids with the top bit set are kept for nodes the
/// [`TreeBuilder`](crate::TreeBuilder) adds itself.
///
/// ```
/// use syrp_a11y::ElementId;
/// assert_eq!(ElementId::from(7).get(), 7);
/// assert_eq!(ElementId::new(1 << 40).map(ElementId::get), Some(1 << 40));
/// assert_eq!(ElementId::new(1 << 63), None);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ElementId(u64);

impl ElementId {
    /// The first id kept for the builder's own nodes.
    pub(crate) const RESERVED: u64 = 1 << 63;

    /// An id, or `None` if the top bit of `raw` is set.
    ///
    /// ```
    /// assert!(syrp_a11y::ElementId::new(0).is_some());
    /// ```
    #[must_use]
    pub const fn new(raw: u64) -> Option<Self> {
        if raw < Self::RESERVED {
            Some(Self(raw))
        } else {
            None
        }
    }

    /// The number.
    ///
    /// ```
    /// assert_eq!(syrp_a11y::ElementId::from(3).get(), 3);
    /// ```
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    pub(crate) const fn node(self) -> NodeId {
        NodeId(self.0)
    }
}

impl From<u32> for ElementId {
    fn from(raw: u32) -> Self {
        Self(raw.into())
    }
}

/// One accessible element: what it is, what it is called, where it is, what can be done to
/// it, and its children in reading order. A tree of these is what
/// [`TreeBuilder::update`](crate::TreeBuilder::update) takes.
///
/// ```
/// use syrp_a11y::{ActionKind, Actions, Element, Role, State};
/// use syrp_geom::Rect;
/// let window = Element::new(1, Role::Window).with_title("Synth").with_child(
///     Element::new(2, Role::Button)
///         .with_title("Play")
///         .with_bounds(Rect::new(10.0, 10.0, 80.0, 24.0))
///         .with_state(State::new().with_focusable())
///         .with_actions(Actions::new().with(ActionKind::Press, || println!("playing"))),
/// );
/// assert_eq!(window.children()[0].title(), "Play");
/// ```
#[doc(alias = "AccessibilityHandler")]
pub struct Element {
    pub(crate) id: ElementId,
    pub(crate) role: Role,
    pub(crate) name: String,
    pub(crate) title: String,
    pub(crate) description: String,
    pub(crate) help: String,
    pub(crate) bounds: Option<Rect<f64>>,
    pub(crate) state: State,
    pub(crate) actions: Actions,
    pub(crate) interfaces: Interfaces,
    pub(crate) children: Vec<Element>,
}

/// The optional interfaces of an element.
#[derive(Default)]
pub(crate) struct Interfaces {
    pub(crate) value: Option<ValueInterface>,
    pub(crate) text: Option<Box<dyn TextInterface>>,
    pub(crate) table: Option<Box<dyn TableInterface>>,
    pub(crate) cell: Option<Box<dyn CellInterface>>,
}

impl Element {
    /// An element with no name, state, actions or children.
    ///
    /// ```
    /// use syrp_a11y::{Element, Role};
    /// assert_eq!(Element::new(1, Role::Group).role(), Role::Group);
    /// ```
    #[must_use]
    pub fn new(id: impl Into<ElementId>, role: Role) -> Self {
        Self {
            id: id.into(),
            role,
            name: String::new(),
            title: String::new(),
            description: String::new(),
            help: String::new(),
            bounds: None,
            state: State::new(),
            actions: Actions::new(),
            interfaces: Interfaces::default(),
            children: Vec::new(),
        }
    }

    /// Sets the name. The component's name, read when there is no title.
    ///
    /// ```
    /// use syrp_a11y::{Element, Role};
    /// assert_eq!(Element::new(1, Role::Button).with_name("Play").name(), "Play");
    /// ```
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// The name, empty if there is none.
    ///
    /// ```
    /// use syrp_a11y::{Element, Role};
    /// assert_eq!(Element::new(1, Role::Button).name(), "");
    /// ```
    #[doc(alias = "getName")]
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Sets the title. The title, as a person would read it out: short, and matching any visible title.
    ///
    /// ```
    /// use syrp_a11y::{Element, Role};
    /// assert_eq!(Element::new(1, Role::Button).with_title("Play").title(), "Play");
    /// ```
    #[must_use]
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    /// The title, empty if there is none.
    ///
    /// ```
    /// use syrp_a11y::{Element, Role};
    /// assert_eq!(Element::new(1, Role::Button).title(), "");
    /// ```
    #[doc(alias = "getTitle")]
    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Sets the description. A short description, ideally one word, without the kind of element.
    ///
    /// ```
    /// use syrp_a11y::{Element, Role};
    /// assert_eq!(Element::new(1, Role::Button).with_description("Play").description(), "Play");
    /// ```
    #[must_use]
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    /// The description, empty if there is none.
    ///
    /// ```
    /// use syrp_a11y::{Element, Role};
    /// assert_eq!(Element::new(1, Role::Button).description(), "");
    /// ```
    #[doc(alias = "getDescription")]
    #[must_use]
    pub fn description(&self) -> &str {
        &self.description
    }

    /// Sets the help. Help text, such as a tooltip's.
    ///
    /// ```
    /// use syrp_a11y::{Element, Role};
    /// assert_eq!(Element::new(1, Role::Button).with_help("Play").help(), "Play");
    /// ```
    #[must_use]
    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = help.into();
        self
    }

    /// The help, empty if there is none.
    ///
    /// ```
    /// use syrp_a11y::{Element, Role};
    /// assert_eq!(Element::new(1, Role::Button).help(), "");
    /// ```
    #[doc(alias = "getHelp")]
    #[must_use]
    pub fn help(&self) -> &str {
        &self.help
    }

    /// Sets the bounds, in logical units from the top left of the peer, not of the parent.
    /// Bounds that are not finite count as none.
    ///
    /// ```
    /// use syrp_a11y::{Element, Role};
    /// use syrp_geom::Rect;
    /// let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
    /// assert_eq!(Element::new(1, Role::Image).with_bounds(bounds).bounds(), Some(bounds));
    /// ```
    #[must_use]
    pub fn with_bounds(mut self, bounds: Rect<f64>) -> Self {
        self.bounds = Some(bounds);
        self
    }

    /// Sets the state.
    ///
    /// ```
    /// use syrp_a11y::{Element, Role, State};
    /// let on = State::new().with_checkable().with_checked();
    /// assert!(Element::new(1, Role::ToggleButton).with_state(on).state().is_checked());
    /// ```
    #[must_use]
    pub fn with_state(mut self, state: State) -> Self {
        self.state = state;
        self
    }

    /// Sets the actions. See [`Element`] for an example.
    ///
    /// ```
    /// use syrp_a11y::{Actions, Element, Role};
    /// let _ = Element::new(1, Role::Button).with_actions(Actions::new());
    /// ```
    #[must_use]
    pub fn with_actions(mut self, actions: Actions) -> Self {
        self.actions = actions;
        self
    }

    /// Gives the element a value.
    ///
    /// ```
    /// # fn f(value: syrp_a11y::ValueInterface) {
    /// let _ = syrp_a11y::Element::new(1, syrp_a11y::Role::Slider).with_value(value);
    /// # }
    /// ```
    #[must_use]
    pub fn with_value(mut self, value: ValueInterface) -> Self {
        self.interfaces.value = Some(value);
        self
    }

    /// Gives the element text that can be read piece by piece. Roles that are not text
    /// ([`Role::EditableText`], [`Role::StaticText`], [`Role::Label`] and an editable
    /// [`Role::ComboBox`] are) show it as a plain value instead.
    ///
    /// ```
    /// # fn f(text: impl syrp_a11y::TextInterface + 'static) {
    /// let _ = syrp_a11y::Element::new(1, syrp_a11y::Role::EditableText).with_text(text);
    /// # }
    /// ```
    #[must_use]
    pub fn with_text(mut self, text: impl TextInterface + 'static) -> Self {
        self.interfaces.text = Some(Box::new(text));
        self
    }

    /// Makes the element a table.
    ///
    /// ```
    /// # fn f(table: impl syrp_a11y::TableInterface + 'static) {
    /// let _ = syrp_a11y::Element::new(1, syrp_a11y::Role::Table).with_table(table);
    /// # }
    /// ```
    #[must_use]
    pub fn with_table(mut self, table: impl TableInterface + 'static) -> Self {
        self.interfaces.table = Some(Box::new(table));
        self
    }

    /// Makes the element a cell, row or tree item that knows its place.
    ///
    /// ```
    /// # fn f(cell: impl syrp_a11y::CellInterface + 'static) {
    /// let _ = syrp_a11y::Element::new(1, syrp_a11y::Role::TreeItem).with_cell(cell);
    /// # }
    /// ```
    #[must_use]
    pub fn with_cell(mut self, cell: impl CellInterface + 'static) -> Self {
        self.interfaces.cell = Some(Box::new(cell));
        self
    }

    /// Adds a child after the others.
    ///
    /// ```
    /// use syrp_a11y::{Element, Role};
    /// let list = Element::new(1, Role::List).with_child(Element::new(2, Role::ListItem));
    /// assert_eq!(list.children().len(), 1);
    /// ```
    #[must_use]
    pub fn with_child(mut self, child: Element) -> Self {
        self.children.push(child);
        self
    }

    /// Adds children after the others.
    ///
    /// ```
    /// use syrp_a11y::{Element, Role};
    /// let items = (2..5).map(|id| Element::new(id, Role::ListItem));
    /// assert_eq!(Element::new(1, Role::List).with_children(items).children().len(), 3);
    /// ```
    #[must_use]
    pub fn with_children(mut self, children: impl IntoIterator<Item = Element>) -> Self {
        self.children.extend(children);
        self
    }

    /// The id.
    ///
    /// ```
    /// use syrp_a11y::{Element, Role};
    /// assert_eq!(Element::new(4, Role::Group).id().get(), 4);
    /// ```
    #[must_use]
    pub fn id(&self) -> ElementId {
        self.id
    }

    /// The role.
    ///
    /// ```
    /// use syrp_a11y::{Element, Role};
    /// assert_eq!(Element::new(4, Role::Group).role(), Role::Group);
    /// ```
    #[doc(alias = "getRole")]
    #[must_use]
    pub fn role(&self) -> Role {
        self.role
    }

    /// The bounds. See [`Element::with_bounds`].
    ///
    /// ```
    /// use syrp_a11y::{Element, Role};
    /// assert_eq!(Element::new(4, Role::Group).bounds(), None);
    /// ```
    #[must_use]
    pub fn bounds(&self) -> Option<Rect<f64>> {
        self.bounds
    }

    /// The state.
    ///
    /// ```
    /// use syrp_a11y::{Element, Role, State};
    /// assert_eq!(Element::new(4, Role::Group).state(), State::new());
    /// ```
    #[doc(alias = "getCurrentState")]
    #[must_use]
    pub fn state(&self) -> State {
        self.state
    }

    /// The children, in reading order.
    ///
    /// ```
    /// use syrp_a11y::{Element, Role};
    /// assert!(Element::new(4, Role::Group).children().is_empty());
    /// ```
    #[must_use]
    pub fn children(&self) -> &[Element] {
        &self.children
    }

    /// Whether the element is left out of the tree, its children taking its place: it has
    /// the ignored state or [`Role::Ignored`].
    ///
    /// ```
    /// use syrp_a11y::{Element, Role};
    /// assert!(Element::new(4, Role::Ignored).is_ignored());
    /// ```
    #[must_use]
    pub fn is_ignored(&self) -> bool {
        self.state.is_ignored() || self.role == Role::Ignored
    }
}

impl fmt::Debug for Element {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Element")
            .field("id", &self.id)
            .field("role", &self.role)
            .field("title", &self.title)
            .field("state", &self.state)
            .field("actions", &self.actions)
            .field("children", &self.children)
            .finish_non_exhaustive()
    }
}
