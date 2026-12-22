//! B2: what the interfaces answer ends up in the nodes.

mod common;

use common::{Field, Grid, Number, node};
use std::ops::Range;
use syrp_a11y::{
    CellInterface, Element, ElementId, Role, State, TextInterface, TreeBuilder, ValueInterface,
    ValueRange,
};
use syrp_peer_api::{
    TreeUpdate,
    accesskit::{self, Action, Node, NodeId, TextDirection},
};

fn build(element: Element) -> TreeUpdate {
    TreeBuilder::new().update(element).expect("ids are unique")
}

fn runs(update: &TreeUpdate) -> Vec<&Node> {
    let runs = node(update, 1)
        .children()
        .iter()
        .map(|id| node(update, id.0));
    runs.inspect(|run| assert_eq!(run.role(), accesskit::Role::TextRun))
        .collect()
}

fn text_runs(field: Field) -> (TreeUpdate, Vec<String>) {
    let update = build(Element::new(1, Role::EditableText).with_text(field));
    let texts = runs(&update)
        .iter()
        .map(|run| run.value().unwrap().to_string())
        .collect();
    (update, texts)
}

#[test]
fn b2_text_values_are_copied() {
    let value = ValueInterface::from_text(Field::new("Bass"));
    let update = build(Element::new(1, Role::ComboBox).with_value(value));
    let node = node(&update, 1);
    assert_eq!((node.value(), node.numeric_value()), (Some("Bass"), None));
    assert!(node.supports_action(Action::SetValue) && !node.is_read_only());
    assert!(!node.supports_action(Action::Increment));
}

#[test]
fn b2_ranged_values_are_copied() {
    let number = Number {
        unit: "Hz",
        ..Number::within(440.0, 20.0, 2000.0, 1.0)
    };
    let update = build(Element::new(1, Role::Slider).with_value(ValueInterface::ranged(number)));
    let node = node(&update, 1);
    assert_eq!(node.numeric_value(), Some(440.0));
    assert_eq!(
        (node.min_numeric_value(), node.max_numeric_value()),
        (Some(20.0), Some(2000.0))
    );
    assert_eq!(
        (node.numeric_value_step(), node.value()),
        (Some(1.0), Some("440 Hz"))
    );
    assert!(node.supports_action(Action::Increment) && node.supports_action(Action::Decrement));
}

#[test]
fn b2_plain_numbers_have_no_range_or_text() {
    let number = Number {
        read_only: true,
        ..Number::new(0.5)
    };
    let update = build(Element::new(1, Role::Slider).with_value(ValueInterface::numeric(number)));
    let node = node(&update, 1);
    assert_eq!((node.numeric_value(), node.value()), (Some(0.5), None));
    assert_eq!(
        (node.min_numeric_value(), node.numeric_value_step()),
        (None, None)
    );
    assert!(node.is_read_only() && !node.supports_action(Action::SetValue));
}

#[test]
fn b2_a_number_that_is_not_finite_is_left_out() {
    let value = ValueInterface::numeric(Number::new(f64::NAN));
    assert_eq!((value.number(), value.text()), (None, String::new()));
    let update = build(Element::new(1, Role::Slider).with_value(value));
    assert_eq!(node(&update, 1).numeric_value(), None);
}

#[test]
fn b2_values_are_set_within_their_range() {
    let number = Number::within(5.0, 0.0, 10.0, 1.0);
    let mut value = ValueInterface::ranged(number.clone());
    assert!(value.set_number(99.0) && *number.value.borrow() == 10.0);
    assert!(value.set_text(" -3 ") && *number.value.borrow() == 0.0);
    assert!(!value.set_text("loud") && !value.set_number(f64::NAN));
    assert_eq!(value.number(), Some(0.0));

    let locked = Number {
        read_only: true,
        ..number
    };
    let mut value = ValueInterface::ranged(locked);
    assert!(!value.set_number(4.0) && !value.set_text("4"));
    assert_eq!(value.number(), Some(0.0));
}

#[test]
fn b2_ranges_must_make_sense() {
    assert!(ValueRange::new(0.0, 0.0, 0.0).is_some());
    for (min, max, step) in [(1.0, 0.0, 0.1), (0.0, 1.0, -0.1), (0.0, f64::INFINITY, 0.1)] {
        assert!(ValueRange::new(min, max, step).is_none());
    }
}

#[test]
fn b2_text_is_split_at_line_breaks() {
    let (update, texts) = text_runs(Field::new("one\ntwo\r\n"));
    assert_eq!(texts, ["one\n", "two\r\n", ""]);
    let runs = runs(&update);
    assert_eq!(runs[1].character_lengths(), [1, 1, 1, 2]); // CRLF is one character
    assert_eq!(runs[0].character_positions(), None);
}

#[test]
fn b2_empty_text_has_a_place_for_the_caret() {
    let (update, texts) = text_runs(Field::new(""));
    assert_eq!(texts, [""]);
    let selection = node(&update, 1).text_selection().unwrap();
    assert_eq!(selection.focus.node, node(&update, 1).children()[0]);
    assert_eq!(
        (selection.anchor, selection.focus.character_index),
        (selection.focus, 0)
    );
}

#[test]
fn b2_wrapped_lines_become_runs_with_positions() {
    let (update, texts) = text_runs(Field {
        width: Some(4),
        ..Field::new("abcdefg")
    });
    assert_eq!(texts, ["abcd", "efg"]);
    let second = runs(&update)[1];
    assert_eq!(
        second.bounds(),
        Some(accesskit::Rect::new(0.0, 10.0, 30.0, 20.0))
    );
    assert_eq!(second.character_positions(), Some(&[0.0, 10.0, 20.0][..]));
    assert_eq!(second.character_widths(), Some(&[10.0; 3][..]));
    assert_eq!(second.previous_on_line(), None);
}

#[test]
fn b2_right_to_left_text_gets_its_own_run() {
    let field = Field {
        width: Some(100),
        rtl: 3..7,
        ..Field::new("abcאבגדef")
    };
    let (update, texts) = text_runs(field);
    assert_eq!(texts, ["abc", "אבגד", "ef"]);
    let (runs, ids) = (runs(&update), node(&update, 1).children());
    assert_eq!(runs[0].text_direction(), Some(TextDirection::LeftToRight));
    assert_eq!(runs[1].text_direction(), Some(TextDirection::RightToLeft));
    assert_eq!(
        runs[1].character_positions(),
        Some(&[0.0, 10.0, 20.0, 30.0][..])
    );
    assert_eq!(
        (runs[0].next_on_line(), runs[1].previous_on_line()),
        (Some(ids[1]), Some(ids[0]))
    );
    assert_eq!(runs[1].next_on_line(), Some(ids[2]));
}

#[test]
fn b2_long_lines_are_split_to_fit_accesskit() {
    let (update, texts) = text_runs(Field::new(&"word ".repeat(100)));
    assert_eq!(
        texts.iter().map(String::len).collect::<Vec<_>>(),
        [255, 245]
    );
    let ids = node(&update, 1).children();
    assert_eq!(runs(&update)[0].next_on_line(), Some(ids[1]));
}

#[test]
fn b2_words_start_after_spaces_and_graphemes_stay_whole() {
    let (update, _) = text_runs(Field::new("hi e\u{301}a  there"));
    let run = runs(&update)[0];
    assert_eq!(run.character_lengths()[..5], [1, 1, 1, 3, 1]);
    assert_eq!(run.word_starts(), [0, 3, 7]);
}

#[test]
fn b2_huge_graphemes_are_split_by_char() {
    let (update, texts) = text_runs(Field::new(&format!("e{}", "\u{301}".repeat(200))));
    assert_eq!(texts.concat().len(), 401);
    let lengths = runs(&update)
        .into_iter()
        .map(|run| run.character_lengths().len());
    assert_eq!(lengths.sum::<usize>(), 201);
}

#[test]
fn b2_selection_counts_chars_and_keeps_its_direction() {
    // "e\u{301}" is two chars and one character.
    let forwards = Field::new("ae\u{301}b\ncd").select(3..6);
    let (update, _) = text_runs(forwards);
    let (ids, selection) = (
        node(&update, 1).children(),
        node(&update, 1).text_selection(),
    );
    let selection = selection.unwrap();
    assert_eq!(
        (selection.anchor.node, selection.anchor.character_index),
        (ids[0], 2)
    );
    assert_eq!(
        (selection.focus.node, selection.focus.character_index),
        (ids[1], 1)
    );

    let backwards = Field {
        caret: Some(3),
        ..Field::new("ae\u{301}b\ncd").select(3..6)
    };
    let (update, _) = text_runs(backwards);
    let selection = node(&update, 1).text_selection().unwrap();
    assert_eq!(
        (
            selection.anchor.character_index,
            selection.focus.character_index
        ),
        (1, 2)
    );
}

#[test]
fn b2_a_selection_past_the_end_is_cut_off() {
    let (update, _) = text_runs(Field::new("abc").select(1..99));
    let selection = node(&update, 1).text_selection().unwrap();
    assert_eq!(
        (
            selection.anchor.character_index,
            selection.focus.character_index
        ),
        (1, 3)
    );
}

#[test]
fn b2_protected_text_is_never_exposed() {
    let field = Field {
        protected: true,
        ..Field::new("hunter two").select(3..3)
    };
    let (update, texts) = text_runs(field.clone());
    assert_eq!(texts, ["•".repeat(10)]);
    assert_eq!(node(&update, 1).role(), accesskit::Role::PasswordInput);
    assert!(runs(&update)[0].word_starts().is_empty());
    assert!(!format!("{update:?}").contains("hunter"));

    let update = build(Element::new(1, Role::Group).with_text(field));
    assert!(!format!("{update:?}").contains("hunter"));
}

#[test]
fn b2_text_refines_the_role() {
    let role = |role, field: Field| node(&build(Element::new(1, role).with_text(field)), 1).role();
    let multi_line = Field {
        multi_line: true,
        ..Field::new("a")
    };
    let read_only = Field {
        read_only: true,
        ..Field::new("a")
    };
    assert_eq!(
        role(Role::EditableText, multi_line),
        accesskit::Role::MultilineTextInput
    );
    assert_eq!(
        role(Role::ComboBox, Field::new("a")),
        accesskit::Role::EditableComboBox
    );
    assert_eq!(role(Role::ComboBox, read_only), accesskit::Role::ComboBox);
}

#[test]
fn b2_text_on_other_roles_is_a_value_syrp_choice() {
    let update = build(Element::new(1, Role::Group).with_text(Field::new("a\nb")));
    let node = node(&update, 1);
    assert_eq!((node.value(), node.children().len()), (Some("a\nb"), 0));
    assert!(!node.supports_action(Action::SetTextSelection));
}

#[test]
fn b2_replace_selection_edits_the_text() {
    let mut field = Field::new("héllo wörld").select(1..5);
    field.replace_selection("ey,");
    assert_eq!((&*field.text(), field.selection()), ("hey, wörld", 4..4));
    let mut field = Field::new("ab").select(9..9);
    field.replace_selection("c");
    assert_eq!((&*field.text(), field.selection()), ("abc", 3..3));
    #[expect(clippy::reversed_empty_ranges)] // an interface may answer anything
    let mut field = Field::new("abcd").select(3..1);
    field.replace_selection("x");
    assert_eq!((&*field.text(), field.selection()), ("abcxd", 4..4));
}

struct Leaf;

impl CellInterface for Leaf {
    fn disclosure_level(&self) -> usize {
        2
    }
    fn disclosed_rows(&self) -> Vec<ElementId> {
        [62, 63, 999].map(ElementId::from).to_vec()
    }
    fn rows(&self) -> Option<Range<usize>> {
        Some(7..9)
    }
}

#[test]
fn b2_tables_place_their_header_rows_and_cells() {
    let titles = [51, 52, 53].map(|id| Element::new(id, Role::Cell).with_title("Title"));
    let header = Element::new(50, Role::TableHeader).with_children(titles);
    let cells = [100, 102].map(|id| Element::new(id, Role::Cell));
    let row = Element::new(61, Role::Row).with_children(cells);
    let table = Element::new(1, Role::Table).with_table(Grid::default());
    let update = build(table.with_child(header).with_child(row));

    let table = node(&update, 1);
    assert_eq!(
        (table.row_count(), table.column_count()),
        (Some(1000), Some(3))
    );
    let title = node(&update, 53);
    assert_eq!(
        (title.role(), title.column_index()),
        (accesskit::Role::ColumnHeader, Some(2))
    );
    assert_eq!(node(&update, 61).row_index(), Some(0));
    let cell = node(&update, 102);
    assert_eq!((cell.row_index(), cell.row_span()), (Some(0), Some(1)));
    assert_eq!(
        (cell.column_index(), cell.column_span()),
        (Some(2), Some(2))
    );
    assert!(cell.supports_action(Action::ScrollIntoView));
}

#[test]
fn b2_cells_know_their_level_and_what_they_disclose() {
    let cell = Element::new(300, Role::TreeItem).with_cell(Leaf);
    let ignored = Element::new(63, Role::Row).with_state(State::new().with_ignored());
    let table = Element::new(1, Role::Table).with_table(Grid::default());
    let rows = [cell, Element::new(62, Role::Row), ignored];
    let update = build(table.with_children(rows));
    let cell = node(&update, 300);
    assert_eq!(cell.level(), Some(2));
    assert_eq!((cell.row_index(), cell.row_span()), (Some(7), Some(2))); // its own answer wins
    assert_eq!(cell.controls(), [NodeId(62)]); // and only rows that are in the tree
}
