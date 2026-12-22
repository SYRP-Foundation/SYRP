//! Carries out what assistive technology asks for.

use syrp_peer_api::{
    ActionRequest,
    accesskit::{Action, ActionData, NodeId, TreeId},
};

use crate::{ActionKind, ElementId, TreeBuilder, tree::Entry};

/// The actions an element can offer.
pub(crate) const ACTIONS: [Action; 11] = [
    Action::Click,
    Action::Focus,
    Action::ShowContextMenu,
    Action::Expand,
    Action::Collapse,
    Action::ScrollIntoView,
    Action::SetValue,
    Action::Increment,
    Action::Decrement,
    Action::ReplaceSelectedText,
    Action::SetTextSelection,
];

/// How [`TreeBuilder::handle`] dealt with a request.
///
/// ```
/// assert!(syrp_a11y::Handled::Done.is_done());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[must_use]
pub enum Handled {
    /// It was carried out.
    Done,
    /// The element is not in the tree: it never was, was removed or is ignored.
    NotFound,
    /// The element does not offer the action, or the request lacks the data it needs.
    Unsupported,
}

impl Handled {
    /// Whether the request was carried out.
    ///
    /// ```
    /// assert!(!syrp_a11y::Handled::NotFound.is_done());
    /// ```
    #[must_use]
    pub const fn is_done(self) -> bool {
        matches!(self, Self::Done)
    }
}

impl From<bool> for Handled {
    fn from(done: bool) -> Self {
        if done { Self::Done } else { Self::Unsupported }
    }
}

impl TreeBuilder {
    /// Carries out a request from assistive technology, as
    /// [`Event::AccessibilityAction`](syrp_peer_api::Event::AccessibilityAction) delivers
    /// it, by running the element's callback or an interface's setter.
    ///
    /// * `Click` runs [`ActionKind::Press`], or [`ActionKind::Toggle`] if there is none; a
    ///   checkable element tries them the other way round.
    /// * `Expand` and `Collapse` run an expandable element's [`ActionKind::ShowMenu`],
    ///   unless it is already as asked.
    /// * `Focus` moves the builder's focus as well as running [`ActionKind::Focus`].
    /// * `ScrollIntoView` runs [`ActionKind::Raise`], or shows the cell in its table.
    /// * `Increment` and `Decrement` move a ranged value by its step, or by a hundredth of
    ///   the range if it moves smoothly.
    ///
    /// Callbacks and setters run before this returns, so they cannot use the builder.
    /// Build and send the next update once they changed something.
    ///
    /// ```
    /// use syrp_a11y::{ActionKind, Actions, Element, Handled, Role, TreeBuilder};
    /// use syrp_peer_api::accesskit::{Action, ActionRequest, NodeId, TreeId};
    /// let play = Actions::new().with(ActionKind::Press, || println!("playing"));
    /// let mut builder = TreeBuilder::new();
    /// builder.update(Element::new(1, Role::Button).with_actions(play))?;
    /// let request = |action, node| ActionRequest {
    ///     action,
    ///     target_tree: TreeId::ROOT,
    ///     target_node: NodeId(node),
    ///     data: None,
    /// };
    /// assert_eq!(builder.handle(request(Action::Click, 1)), Handled::Done);
    /// assert_eq!(builder.handle(request(Action::Focus, 1)), Handled::Unsupported);
    /// assert_eq!(builder.handle(request(Action::Click, 2)), Handled::NotFound);
    /// # Ok::<(), syrp_a11y::A11yError>(())
    /// ```
    #[doc(alias = "invoke")]
    pub fn handle(&mut self, request: ActionRequest) -> Handled {
        if request.target_tree != TreeId::ROOT {
            return Handled::NotFound;
        }
        if self
            .announcements
            .iter()
            .any(|(id, _)| *id == request.target_node)
        {
            return Handled::Unsupported;
        }
        let Some(id) = self.element_of(request.target_node) else {
            return Handled::NotFound;
        };
        let Some(entry) = self.entries.get_mut(&id.node()) else {
            return Handled::NotFound;
        };
        if !entry.supports(request.action) {
            return Handled::Unsupported;
        }
        match request.action {
            Action::Focus => {
                entry.actions.invoke(ActionKind::Focus);
                self.focus = Some(id);
                Handled::Done
            }
            Action::ScrollIntoView if !entry.actions.contains(ActionKind::Raise) => {
                let table = entry
                    .table
                    .and_then(|table| self.entries.get_mut(&table.node()));
                let table = table.and_then(|entry| entry.interfaces.table.as_mut());
                table.map(|table| table.show_cell(id)).is_some().into()
            }
            action => entry.perform(action, request.data).into(),
        }
    }

    /// The element a node belongs to: itself, or the one whose text a text run is part of.
    fn element_of(&self, node: NodeId) -> Option<ElementId> {
        if let Some(id) = ElementId::new(node.0) {
            return Some(id);
        }
        let entry = |id: &ElementId| self.entries.get(&id.node());
        let mut owners = self.runs.keys();
        owners
            .find(|id| entry(id).is_some_and(|e| e.text.contains(node)))
            .copied()
    }
}

impl Entry {
    /// Whether the element offers `action`. Decides both what the node says it supports and
    /// what [`TreeBuilder::handle`] carries out.
    pub(crate) fn supports(&self, action: Action) -> bool {
        let value = self.interfaces.value.as_ref().filter(|v| !v.is_read_only());
        let text = self.interfaces.text.as_ref();
        let editable = text.is_some_and(|text| !text.is_read_only());
        let has = |kind| self.actions.contains(kind);
        match action {
            Action::Click => has(ActionKind::Press) || has(ActionKind::Toggle),
            Action::Focus => has(ActionKind::Focus) || self.state.is_focusable(),
            Action::ShowContextMenu => has(ActionKind::ShowMenu),
            Action::Expand | Action::Collapse => {
                has(ActionKind::ShowMenu) && self.state.is_expandable()
            }
            Action::ScrollIntoView => has(ActionKind::Raise) || self.table.is_some(),
            Action::SetValue => editable || value.is_some(),
            Action::Increment | Action::Decrement => value.is_some_and(|v| v.range().is_some()),
            Action::ReplaceSelectedText => editable,
            Action::SetTextSelection => !self.text.is_empty(),
            _ => false,
        }
    }

    /// Carries out a supported action. Returns false if `data` does not fit it.
    fn perform(&mut self, action: Action, data: Option<ActionData>) -> bool {
        let value = &mut self.interfaces.value;
        let editable = self
            .interfaces
            .text
            .as_mut()
            .filter(|text| !text.is_read_only());
        match (action, data) {
            (Action::Click, _) => {
                let mut kinds = [ActionKind::Press, ActionKind::Toggle];
                if self.state.is_checkable() {
                    kinds.reverse();
                }
                kinds.into_iter().any(|kind| self.actions.invoke(kind))
            }
            (Action::Expand, _) if self.state.is_expanded() => true,
            (Action::Collapse, _) if !self.state.is_expanded() => true,
            (Action::ShowContextMenu | Action::Expand | Action::Collapse, _) => {
                self.actions.invoke(ActionKind::ShowMenu)
            }
            (Action::ScrollIntoView, _) => self.actions.invoke(ActionKind::Raise),
            (Action::SetValue, Some(ActionData::Value(new))) => match (editable, value) {
                (Some(text), _) => {
                    text.set_text(&new);
                    true
                }
                (None, Some(value)) => value.set_text(&new),
                (None, None) => false,
            },
            (Action::SetValue, Some(ActionData::NumericValue(new))) => {
                value.as_mut().is_some_and(|value| value.set_number(new))
            }
            (Action::Increment | Action::Decrement, _) => value.as_mut().is_some_and(|value| {
                let (Some(now), Some(range)) = (value.number(), value.range()) else {
                    return false;
                };
                let smooth = (range.max() - range.min()) / 100.0;
                let step = if range.step() > 0.0 {
                    range.step()
                } else {
                    smooth
                };
                let up = action == Action::Increment;
                value.set_number(if up { now + step } else { now - step })
            }),
            (Action::ReplaceSelectedText, Some(ActionData::Value(new))) => {
                editable.map(|text| text.replace_selection(&new)).is_some()
            }
            (Action::SetTextSelection, Some(ActionData::SetTextSelection(new))) => {
                let ends = (self.text.offset(&new.anchor), self.text.offset(&new.focus));
                let (Some(a), Some(b)) = ends else {
                    return false;
                };
                let text = self.interfaces.text.as_mut();
                text.map(|text| text.set_selection(a.min(b)..a.max(b)))
                    .is_some()
            }
            _ => false,
        }
    }
}
