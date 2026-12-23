//! Interfaces backed by shared state, so a test can see what a setter did.
#![allow(dead_code)] // not every test file uses all of them

use std::{borrow::Cow, cell::RefCell, ops::Range, rc::Rc};

use syrp_a11y::{
    ElementId, NumericValue, RangedValue, TableInterface, TextInterface, TextValue, ValueRange,
};
use syrp_geom::Rect;
use syrp_peer_api::{
    ActionRequest, TreeUpdate,
    accesskit::{Action, ActionData, Node, NodeId, TreeId},
};

pub fn node(update: &TreeUpdate, id: u64) -> &Node {
    let mut nodes = update.nodes.iter();
    nodes
        .find(|(node, _)| node.0 == id)
        .map(|(_, n)| n)
        .expect("the node is in the update")
}

pub fn ids(update: &TreeUpdate) -> Vec<u64> {
    let mut ids: Vec<_> = update.nodes.iter().map(|(id, _)| id.0).collect();
    ids.sort_unstable();
    ids
}

pub fn request(id: u64, action: Action, data: Option<ActionData>) -> ActionRequest {
    ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node: NodeId(id),
        data,
    }
}

/// A number, or a number in a range.
#[derive(Clone)]
pub struct Number {
    pub value: Rc<RefCell<f64>>,
    pub range: Option<ValueRange>,
    pub read_only: bool,
    pub unit: &'static str,
}

impl Number {
    pub fn new(value: f64) -> Self {
        Self {
            value: Rc::new(RefCell::new(value)),
            range: None,
            read_only: false,
            unit: "",
        }
    }

    pub fn within(value: f64, min: f64, max: f64, step: f64) -> Self {
        Self {
            range: ValueRange::new(min, max, step),
            ..Self::new(value)
        }
    }
}

impl NumericValue for Number {
    fn is_read_only(&self) -> bool {
        self.read_only
    }
    fn value(&self) -> f64 {
        *self.value.borrow()
    }
    fn set_value(&mut self, value: f64) {
        *self.value.borrow_mut() = value;
    }
    fn value_text(&self) -> Option<String> {
        (!self.unit.is_empty()).then(|| format!("{} {}", self.value(), self.unit))
    }
}

impl RangedValue for Number {
    fn range(&self) -> Option<ValueRange> {
        self.range
    }
}

/// A text field. With `width`, every character is one unit wide and ten high, and lines
/// wrap after `width` of them.
#[derive(Clone, Default)]
pub struct Field {
    pub text: Rc<RefCell<String>>,
    pub selection: Rc<RefCell<Range<usize>>>,
    pub caret: Option<usize>,
    pub width: Option<usize>,
    pub rtl: Range<usize>,
    pub protected: bool,
    pub read_only: bool,
    pub multi_line: bool,
}

impl Field {
    pub fn new(text: &str) -> Self {
        let field = Self::default();
        *field.text.borrow_mut() = text.into();
        field
    }

    pub fn select(self, range: Range<usize>) -> Self {
        *self.selection.borrow_mut() = range;
        self
    }
}

impl TextInterface for Field {
    fn is_protected(&self) -> bool {
        self.protected
    }
    fn is_read_only(&self) -> bool {
        self.read_only
    }
    fn is_multi_line(&self) -> bool {
        self.multi_line
    }
    fn text(&self) -> Cow<'_, str> {
        self.text.borrow().clone().into()
    }
    fn set_text(&mut self, text: &str) {
        *self.text.borrow_mut() = text.into();
    }
    fn selection(&self) -> Range<usize> {
        self.selection.borrow().clone()
    }
    fn set_selection(&mut self, range: Range<usize>) {
        *self.selection.borrow_mut() = range;
    }
    fn caret(&self) -> Option<usize> {
        self.caret
    }
    fn character_bounds(&self, index: usize) -> Option<Rect<f64>> {
        let width = self.width?;
        let index = if self.rtl.contains(&index) {
            self.rtl.start + self.rtl.end - 1 - index
        } else {
            index
        };
        let (line, column) = (index / width, index % width);
        // Wide enough that half a line's height is less than a character.
        Some(Rect::new(
            column as f64 * 10.0,
            line as f64 * 10.0,
            10.0,
            10.0,
        ))
    }
}

impl TextValue for Field {
    fn is_read_only(&self) -> bool {
        self.read_only
    }
    fn text(&self) -> String {
        self.text.borrow().clone()
    }
    fn set_text(&mut self, text: &str) {
        *self.text.borrow_mut() = text.into();
    }
}

/// A table whose cells have the id `100 * row + column`, rows from 1, and whose header is
/// element 50 and rows are elements 61 and up.
#[derive(Clone, Default)]
pub struct Grid {
    pub shown: Rc<RefCell<Vec<u64>>>,
}

impl TableInterface for Grid {
    fn row_count(&self) -> usize {
        1000
    }
    fn column_count(&self) -> usize {
        3
    }
    fn header(&self) -> Option<ElementId> {
        ElementId::new(50)
    }
    fn row_index(&self, row: ElementId) -> Option<usize> {
        (61..100)
            .contains(&row.get())
            .then(|| row.get() as usize - 61)
    }
    fn cell_rows(&self, cell: ElementId) -> Option<Range<usize>> {
        let row = (cell.get() / 100) as usize;
        (row > 0).then(|| row - 1..row)
    }
    fn cell_columns(&self, cell: ElementId) -> Option<Range<usize>> {
        let column = (cell.get() % 100) as usize;
        (cell.get() >= 100).then_some(column..column + 2)
    }
    fn show_cell(&mut self, cell: ElementId) {
        self.shown.borrow_mut().push(cell.get());
    }
}
