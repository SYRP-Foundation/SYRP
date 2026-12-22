//! What kind of UI element an [`Element`](crate::Element) is.

use syrp_peer_api::accesskit;

/// The kind of UI element, as JUCE's documentation lists them. Pick the one that best
/// describes the element: it decides what a screen reader calls it.
///
/// ```
/// use syrp_a11y::Role;
/// use syrp_peer_api::accesskit;
/// assert_eq!(Role::Slider.to_accesskit(), accesskit::Role::Slider);
/// assert_eq!(Role::ALL.len(), 31);
/// ```
#[doc(alias = "AccessibilityRole")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Role {
    /// A push button.
    Button,
    /// A button that stays on or off.
    ToggleButton,
    /// One of a group of buttons of which one is on.
    RadioButton,
    /// A box that opens a list of choices.
    ComboBox,
    /// A picture.
    Image,
    /// A control that picks a number from a range.
    Slider,
    /// Text that names another element.
    Label,
    /// Text that cannot be edited.
    StaticText,
    /// Text that can be edited.
    EditableText,
    /// An item in a menu.
    MenuItem,
    /// The bar that holds a window's menus.
    MenuBar,
    /// A menu that opens over other content.
    PopupMenu,
    /// Rows and columns of cells.
    Table,
    /// The row of column titles of a table.
    TableHeader,
    /// A column of a table; inside a table's header, that column's title.
    Column,
    /// A row of a table.
    Row,
    /// A cell of a table.
    Cell,
    /// A link.
    Hyperlink,
    /// A list of items.
    List,
    /// An item in a list.
    ListItem,
    /// Items that open to show more items.
    Tree,
    /// An item in a tree.
    TreeItem,
    /// Shows how far a task has got.
    ProgressBar,
    /// Elements that belong together.
    Group,
    /// A dialog box.
    DialogWindow,
    /// A window.
    Window,
    /// A scroll bar.
    ScrollBar,
    /// A hint shown over an element.
    Tooltip,
    /// The picture shown while an app starts.
    SplashScreen,
    /// Not shown to assistive technology; its children take its place.
    Ignored,
    /// None of the others.
    Unspecified,
}

impl Role {
    /// Every role, in the order JUCE's documentation lists them.
    ///
    /// ```
    /// assert!(syrp_a11y::Role::ALL.contains(&syrp_a11y::Role::Cell));
    /// ```
    pub const ALL: [Self; 31] = [
        Self::Button,
        Self::ToggleButton,
        Self::RadioButton,
        Self::ComboBox,
        Self::Image,
        Self::Slider,
        Self::Label,
        Self::StaticText,
        Self::EditableText,
        Self::MenuItem,
        Self::MenuBar,
        Self::PopupMenu,
        Self::Table,
        Self::TableHeader,
        Self::Column,
        Self::Row,
        Self::Cell,
        Self::Hyperlink,
        Self::List,
        Self::ListItem,
        Self::Tree,
        Self::TreeItem,
        Self::ProgressBar,
        Self::Group,
        Self::DialogWindow,
        Self::Window,
        Self::ScrollBar,
        Self::Tooltip,
        Self::SplashScreen,
        Self::Ignored,
        Self::Unspecified,
    ];

    /// The AccessKit role this one becomes. [`TreeBuilder`](crate::TreeBuilder) refines it
    /// for text: a protected [`Role::EditableText`] becomes a password input, one with
    /// several lines a multi-line input, and an editable [`Role::ComboBox`] an editable
    /// combo box.
    ///
    /// ```
    /// use syrp_a11y::Role;
    /// use syrp_peer_api::accesskit;
    /// assert_eq!(Role::DialogWindow.to_accesskit(), accesskit::Role::Dialog);
    /// ```
    #[must_use]
    pub const fn to_accesskit(self) -> accesskit::Role {
        use accesskit::Role as A;
        match self {
            Self::Button => A::Button,
            Self::ToggleButton => A::CheckBox,
            Self::RadioButton => A::RadioButton,
            Self::ComboBox => A::ComboBox,
            Self::Image => A::Image,
            Self::Slider => A::Slider,
            Self::Label | Self::StaticText => A::Label,
            Self::EditableText => A::TextInput,
            Self::MenuItem => A::MenuItem,
            Self::MenuBar => A::MenuBar,
            Self::PopupMenu => A::Menu,
            Self::Table => A::Table,
            Self::TableHeader => A::RowGroup,
            Self::Column => A::ColumnHeader,
            Self::Row => A::Row,
            Self::Cell => A::Cell,
            Self::Hyperlink => A::Link,
            Self::List => A::ListBox,
            Self::ListItem => A::ListBoxOption,
            Self::Tree => A::Tree,
            Self::TreeItem => A::TreeItem,
            Self::ProgressBar => A::ProgressIndicator,
            Self::Group => A::Group,
            Self::DialogWindow => A::Dialog,
            Self::Window | Self::SplashScreen => A::Window,
            Self::ScrollBar => A::ScrollBar,
            Self::Tooltip => A::Tooltip,
            Self::Ignored => A::GenericContainer,
            Self::Unspecified => A::Unknown,
        }
    }

    /// The role an AccessKit role stands for, or `None` if no [`Role`] becomes it.
    /// Where two roles share an AccessKit role, the more general one comes back:
    /// [`Role::StaticText`] for labels and [`Role::Window`] for splash screens.
    ///
    /// ```
    /// use syrp_a11y::Role;
    /// use syrp_peer_api::accesskit;
    /// assert_eq!(Role::from_accesskit(accesskit::Role::PasswordInput), Some(Role::EditableText));
    /// assert_eq!(Role::from_accesskit(accesskit::Role::Marquee), None);
    /// ```
    #[must_use]
    pub const fn from_accesskit(role: accesskit::Role) -> Option<Self> {
        use accesskit::Role as A;
        Some(match role {
            A::Button => Self::Button,
            A::CheckBox => Self::ToggleButton,
            A::RadioButton => Self::RadioButton,
            A::ComboBox | A::EditableComboBox => Self::ComboBox,
            A::Image => Self::Image,
            A::Slider => Self::Slider,
            A::Label => Self::StaticText,
            A::TextInput | A::MultilineTextInput | A::PasswordInput => Self::EditableText,
            A::MenuItem => Self::MenuItem,
            A::MenuBar => Self::MenuBar,
            A::Menu => Self::PopupMenu,
            A::Table => Self::Table,
            A::RowGroup => Self::TableHeader,
            A::ColumnHeader => Self::Column,
            A::Row => Self::Row,
            A::Cell => Self::Cell,
            A::Link => Self::Hyperlink,
            A::ListBox => Self::List,
            A::ListBoxOption => Self::ListItem,
            A::Tree => Self::Tree,
            A::TreeItem => Self::TreeItem,
            A::ProgressIndicator => Self::ProgressBar,
            A::Group => Self::Group,
            A::Dialog => Self::DialogWindow,
            A::Window => Self::Window,
            A::ScrollBar => Self::ScrollBar,
            A::Tooltip => Self::Tooltip,
            A::GenericContainer => Self::Ignored,
            A::Unknown => Self::Unspecified,
            _ => return None,
        })
    }
}
