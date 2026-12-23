//! What an element knows beyond its name and state: a value, text, a table or a cell.
//!
//! The answers are copied into the element's node each time
//! [`TreeBuilder::update`](crate::TreeBuilder::update) runs, and a change asked for by
//! assistive technology comes back through the setters.

use std::{borrow::Cow, fmt, ops::Range};

use syrp_geom::Rect;

use crate::ElementId;

/// A value that is text.
///
/// ```
/// struct Name(String);
/// impl syrp_a11y::TextValue for Name {
///     fn is_read_only(&self) -> bool { false }
///     fn text(&self) -> String { self.0.clone() }
///     fn set_text(&mut self, text: &str) { self.0 = text.into(); }
/// }
/// ```
#[doc(alias = "AccessibilityTextValueInterface")]
pub trait TextValue {
    /// Whether assistive technology may not change the value.
    fn is_read_only(&self) -> bool;
    /// The current value.
    #[doc(alias = "getCurrentValueAsString")]
    fn text(&self) -> String;
    /// Sets the value. Never called while read-only.
    #[doc(alias = "setValueAsString")]
    fn set_text(&mut self, text: &str);
}

/// A value that is a number.
///
/// ```
/// struct Level(f64);
/// impl syrp_a11y::NumericValue for Level {
///     fn is_read_only(&self) -> bool { false }
///     fn value(&self) -> f64 { self.0 }
///     fn set_value(&mut self, value: f64) { self.0 = value; }
/// }
/// ```
#[doc(alias = "AccessibilityNumericValueInterface")]
pub trait NumericValue {
    /// Whether assistive technology may not change the value.
    fn is_read_only(&self) -> bool;
    /// The current value.
    #[doc(alias = "getCurrentValue")]
    fn value(&self) -> f64;
    /// Sets the value. Never called while read-only or with a number that is not finite.
    fn set_value(&mut self, value: f64);
    /// How the value reads, such as "440 Hz". `None`, the default, reads the bare number.
    fn value_text(&self) -> Option<String> {
        None
    }
}

/// A number within a range, such as a slider's.
///
/// ```
/// use syrp_a11y::{NumericValue, RangedValue, ValueRange};
/// struct Gain(f64);
/// impl NumericValue for Gain {
///     fn is_read_only(&self) -> bool { false }
///     fn value(&self) -> f64 { self.0 }
///     fn set_value(&mut self, value: f64) { self.0 = value; }
/// }
/// impl RangedValue for Gain {
///     fn range(&self) -> Option<ValueRange> { ValueRange::new(0.0, 1.0, 0.1) }
/// }
/// ```
#[doc(alias = "AccessibilityRangedNumericValueInterface")]
pub trait RangedValue: NumericValue {
    /// The range, or `None` while there is none.
    fn range(&self) -> Option<ValueRange>;
}

/// The limits of a [`RangedValue`], both inclusive, and the step between values.
///
/// ```
/// use syrp_a11y::ValueRange;
/// let range = ValueRange::new(0.0, 10.0, 0.5).unwrap();
/// assert_eq!((range.min(), range.max(), range.step()), (0.0, 10.0, 0.5));
/// assert!(ValueRange::new(1.0, 0.0, 0.5).is_none());
/// ```
#[doc(alias = "AccessibleValueRange")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ValueRange {
    min: f64,
    max: f64,
    step: f64,
}

impl ValueRange {
    /// A range, or `None` unless all three are finite, `min <= max` and `step >= 0`.
    /// A step of 0 means the value moves smoothly.
    ///
    /// ```
    /// assert!(syrp_a11y::ValueRange::new(0.0, f64::NAN, 1.0).is_none());
    /// ```
    #[must_use]
    pub fn new(min: f64, max: f64, step: f64) -> Option<Self> {
        let finite = min.is_finite() && max.is_finite() && step.is_finite();
        (finite && min <= max && step >= 0.0).then_some(Self { min, max, step })
    }

    /// The lowest value.
    ///
    /// ```
    /// assert_eq!(syrp_a11y::ValueRange::new(-1.0, 1.0, 0.0).unwrap().min(), -1.0);
    /// ```
    #[doc(alias = "getMinimumValue")]
    #[must_use]
    pub const fn min(self) -> f64 {
        self.min
    }

    /// The highest value.
    ///
    /// ```
    /// assert_eq!(syrp_a11y::ValueRange::new(-1.0, 1.0, 0.0).unwrap().max(), 1.0);
    /// ```
    #[doc(alias = "getMaximumValue")]
    #[must_use]
    pub const fn max(self) -> f64 {
        self.max
    }

    /// The step between values, or 0 if the value moves smoothly.
    ///
    /// ```
    /// assert_eq!(syrp_a11y::ValueRange::new(0.0, 1.0, 0.25).unwrap().step(), 0.25);
    /// ```
    #[doc(alias = "getInterval")]
    #[must_use]
    pub const fn step(self) -> f64 {
        self.step
    }
}

/// An element's value, in one of its three forms.
///
/// ```
/// use syrp_a11y::{NumericValue, ValueInterface};
/// struct Level(f64);
/// impl NumericValue for Level {
///     fn is_read_only(&self) -> bool { false }
///     fn value(&self) -> f64 { self.0 }
///     fn set_value(&mut self, value: f64) { self.0 = value; }
/// }
/// let mut value = ValueInterface::numeric(Level(0.5));
/// assert_eq!((value.number(), value.text()), (Some(0.5), "0.5".to_string()));
/// assert!(value.set_text(" 0.75 "));
/// assert_eq!(value.number(), Some(0.75));
/// assert!(!value.set_text("loud"));
/// ```
#[doc(alias = "AccessibilityValueInterface")]
pub struct ValueInterface(Form);

enum Form {
    Text(Box<dyn TextValue>),
    Numeric(Box<dyn NumericValue>),
    Ranged(Box<dyn RangedValue>),
}

impl ValueInterface {
    /// A value that is text.
    ///
    /// ```
    /// # struct Name(String);
    /// # impl syrp_a11y::TextValue for Name {
    /// #     fn is_read_only(&self) -> bool { false }
    /// #     fn text(&self) -> String { self.0.clone() }
    /// #     fn set_text(&mut self, text: &str) { self.0 = text.into(); }
    /// # }
    /// let value = syrp_a11y::ValueInterface::from_text(Name("Bass".into()));
    /// assert_eq!((value.text().as_str(), value.number()), ("Bass", None));
    /// ```
    #[must_use]
    pub fn from_text(value: impl TextValue + 'static) -> Self {
        Self(Form::Text(Box::new(value)))
    }

    /// A value that is a number without limits. See [`ValueInterface`] for an example.
    ///
    /// ```
    /// # struct Level(f64);
    /// # impl syrp_a11y::NumericValue for Level {
    /// #     fn is_read_only(&self) -> bool { true }
    /// #     fn value(&self) -> f64 { self.0 }
    /// #     fn set_value(&mut self, value: f64) { self.0 = value; }
    /// # }
    /// assert!(syrp_a11y::ValueInterface::numeric(Level(1.0)).range().is_none());
    /// ```
    #[must_use]
    pub fn numeric(value: impl NumericValue + 'static) -> Self {
        Self(Form::Numeric(Box::new(value)))
    }

    /// A value that is a number within a range.
    ///
    /// ```
    /// # use syrp_a11y::{NumericValue, RangedValue, ValueInterface, ValueRange};
    /// # struct Gain(f64);
    /// # impl NumericValue for Gain {
    /// #     fn is_read_only(&self) -> bool { false }
    /// #     fn value(&self) -> f64 { self.0 }
    /// #     fn set_value(&mut self, value: f64) { self.0 = value; }
    /// # }
    /// # impl RangedValue for Gain {
    /// #     fn range(&self) -> Option<ValueRange> { ValueRange::new(0.0, 1.0, 0.1) }
    /// # }
    /// let mut value = ValueInterface::ranged(Gain(0.5));
    /// value.set_number(7.0);
    /// assert_eq!(value.number(), Some(1.0)); // kept within the range
    /// ```
    #[must_use]
    pub fn ranged(value: impl RangedValue + 'static) -> Self {
        Self(Form::Ranged(Box::new(value)))
    }

    fn as_number(&self) -> Option<&dyn NumericValue> {
        match &self.0 {
            Form::Text(_) => None,
            Form::Numeric(v) => Some(&**v),
            Form::Ranged(v) => Some(&**v),
        }
    }

    /// Whether assistive technology may not change the value.
    ///
    /// ```
    /// # struct Level(f64);
    /// # impl syrp_a11y::NumericValue for Level {
    /// #     fn is_read_only(&self) -> bool { true }
    /// #     fn value(&self) -> f64 { self.0 }
    /// #     fn set_value(&mut self, value: f64) { self.0 = value; }
    /// # }
    /// let mut value = syrp_a11y::ValueInterface::numeric(Level(1.0));
    /// assert!(value.is_read_only() && !value.set_number(2.0));
    /// ```
    #[must_use]
    pub fn is_read_only(&self) -> bool {
        match &self.0 {
            Form::Text(v) => v.is_read_only(),
            Form::Numeric(v) => v.is_read_only(),
            Form::Ranged(v) => v.is_read_only(),
        }
    }

    /// The value as a number. `None` for text, and for a number that is not finite.
    /// See [`ValueInterface`] for an example.
    ///
    /// ```
    /// # fn f(value: &syrp_a11y::ValueInterface) {
    /// let _: Option<f64> = value.number();
    /// # }
    /// ```
    #[doc(alias = "getCurrentValue")]
    #[must_use]
    pub fn number(&self) -> Option<f64> {
        self.as_number()
            .map(|v| v.value())
            .filter(|v| v.is_finite())
    }

    /// The value as text: what [`NumericValue::value_text`] gives, or else the number.
    /// See [`ValueInterface`] for an example.
    ///
    /// ```
    /// # fn f(value: &syrp_a11y::ValueInterface) {
    /// let _: String = value.text();
    /// # }
    /// ```
    #[doc(alias = "getCurrentValueAsString")]
    #[must_use]
    pub fn text(&self) -> String {
        match &self.0 {
            Form::Text(v) => v.text(),
            _ => self.value_text().unwrap_or_else(|| {
                self.as_number()
                    .map(|v| v.value().to_string())
                    .unwrap_or_default()
            }),
        }
    }

    pub(crate) fn value_text(&self) -> Option<String> {
        match &self.0 {
            Form::Text(v) => Some(v.text()),
            _ => self.as_number().and_then(NumericValue::value_text),
        }
    }

    /// The range, if the value has one. See [`ValueInterface::ranged`] for an example.
    ///
    /// ```
    /// # fn f(value: &syrp_a11y::ValueInterface) {
    /// let _: Option<syrp_a11y::ValueRange> = value.range();
    /// # }
    /// ```
    #[must_use]
    pub fn range(&self) -> Option<ValueRange> {
        match &self.0 {
            Form::Ranged(v) => v.range(),
            _ => None,
        }
    }

    /// Sets a numeric value, kept within the range if there is one. Returns false, and
    /// changes nothing, for text, while read-only or if `value` is not finite.
    /// See [`ValueInterface::ranged`] for an example.
    ///
    /// ```
    /// # fn f(value: &mut syrp_a11y::ValueInterface) {
    /// assert!(!value.set_number(f64::NAN));
    /// # }
    /// ```
    #[doc(alias = "setValue")]
    pub fn set_number(&mut self, value: f64) -> bool {
        if self.is_read_only() || !value.is_finite() {
            return false;
        }
        let range = self.range();
        let value = range.map_or(value, |r| value.clamp(r.min, r.max));
        match &mut self.0 {
            Form::Text(_) => return false,
            Form::Numeric(v) => v.set_value(value),
            Form::Ranged(v) => v.set_value(value),
        }
        true
    }

    /// Sets the value from text; a numeric value takes text that reads as a number.
    /// Returns false, and changes nothing, otherwise or while read-only.
    /// See [`ValueInterface`] for an example.
    ///
    /// ```
    /// # fn f(value: &mut syrp_a11y::ValueInterface) {
    /// let _: bool = value.set_text("0.5");
    /// # }
    /// ```
    #[doc(alias = "setValueAsString")]
    pub fn set_text(&mut self, text: &str) -> bool {
        match &mut self.0 {
            Form::Text(v) if v.is_read_only() => false,
            Form::Text(v) => {
                v.set_text(text);
                true
            }
            _ => text.trim().parse().is_ok_and(|n| self.set_number(n)),
        }
    }
}

impl fmt::Debug for ValueInterface {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ValueInterface").field(&self.text()).finish()
    }
}

/// Text that assistive technology can read by character, word and line, and may edit.
///
/// Every index counts `char`s from the start of the text; ranges past the end are cut off.
///
/// ```
/// use std::{borrow::Cow, ops::Range};
/// struct Field { text: String, selection: Range<usize> }
/// impl syrp_a11y::TextInterface for Field {
///     fn is_read_only(&self) -> bool { false }
///     fn text(&self) -> Cow<'_, str> { Cow::Borrowed(&self.text) }
///     fn set_text(&mut self, text: &str) { self.text = text.into(); }
///     fn selection(&self) -> Range<usize> { self.selection.clone() }
///     fn set_selection(&mut self, range: Range<usize>) { self.selection = range; }
/// }
/// ```
#[doc(alias = "AccessibilityTextInterface")]
pub trait TextInterface {
    /// Whether the text must not be read out, as in a password field. Assistive technology
    /// is then given one bullet per character.
    #[doc(alias = "isDisplayingProtectedText")]
    fn is_protected(&self) -> bool {
        false
    }
    /// Whether the text cannot be edited.
    fn is_read_only(&self) -> bool;
    /// Whether the text can hold more than one line.
    fn is_multi_line(&self) -> bool {
        false
    }
    /// The whole text.
    #[doc(alias = "getAllText")]
    fn text(&self) -> Cow<'_, str>;
    /// Replaces the whole text. Never called while read-only.
    fn set_text(&mut self, text: &str);
    /// The selected characters; empty, at the caret, if none are.
    fn selection(&self) -> Range<usize>;
    /// Selects characters, or moves the caret if the range is empty.
    fn set_selection(&mut self, range: Range<usize>);
    /// Where typed text would go, if that is known. When it is the start of the selection,
    /// the selection was made backwards.
    #[doc(alias = "getTextInsertionOffset")]
    fn caret(&self) -> Option<usize> {
        None
    }
    /// Where a character is drawn, in the same units as the element's bounds. Lines are
    /// told apart by these, so without them only line breaks in the text start a new line.
    #[doc(alias = "getTextBounds")]
    fn character_bounds(&self, index: usize) -> Option<Rect<f64>> {
        let _ = index;
        None
    }
    /// Puts `text` in place of the selection and the caret after it. Never called while
    /// read-only.
    fn replace_selection(&mut self, text: &str) {
        let selection = self.selection();
        let whole = self.text();
        let before = whole.chars().take(selection.start);
        let after = whole.chars().skip(selection.end.max(selection.start));
        let edited: String = before.chain(text.chars()).chain(after).collect();
        let caret = selection.start.min(whole.chars().count()) + text.chars().count();
        drop(whole);
        self.set_text(&edited);
        self.set_selection(caret..caret);
    }
}

/// The rows and columns of a table. Set it on the table's element; it is asked about each
/// element inside the table.
///
/// ```
/// use std::ops::Range;
/// use syrp_a11y::ElementId;
/// struct Grid;
/// impl syrp_a11y::TableInterface for Grid {
///     fn row_count(&self) -> usize { 100 }
///     fn column_count(&self) -> usize { 2 }
///     fn cell_rows(&self, cell: ElementId) -> Option<Range<usize>> {
///         let row = usize::try_from(cell.get() / 10).ok()?;
///         (row > 0).then(|| row - 1..row)
///     }
///     fn cell_columns(&self, cell: ElementId) -> Option<Range<usize>> {
///         let column = usize::try_from(cell.get() % 10).ok()?;
///         Some(column..column + 1)
///     }
/// }
/// ```
#[doc(alias = "AccessibilityTableInterface")]
pub trait TableInterface {
    /// How many rows the table has, those without an element included.
    fn row_count(&self) -> usize;
    /// How many columns the table has.
    fn column_count(&self) -> usize;
    /// The element that holds the column titles, one child per column in order.
    #[doc(alias = "getHeaderHandler")]
    fn header(&self) -> Option<ElementId> {
        None
    }
    /// The index of a row element, or `None` if `row` is not one.
    #[doc(alias = "getRowHandler")]
    fn row_index(&self, row: ElementId) -> Option<usize> {
        let _ = row;
        None
    }
    /// The rows a cell covers, or `None` if `cell` is not a cell of this table.
    #[doc(alias = "getRowSpan")]
    fn cell_rows(&self, cell: ElementId) -> Option<Range<usize>>;
    /// The columns a cell covers, or `None` if `cell` is not a cell of this table.
    #[doc(alias = "getColumnSpan")]
    fn cell_columns(&self, cell: ElementId) -> Option<Range<usize>>;
    /// Scrolls the table, if it has to, so that the cell can be seen.
    fn show_cell(&mut self, cell: ElementId) {
        let _ = cell;
    }
}

/// What a cell, row or tree item knows about its own place. Where both answer, a cell's
/// own rows and columns win over its table's.
///
/// ```
/// struct Nested;
/// impl syrp_a11y::CellInterface for Nested {
///     fn disclosure_level(&self) -> usize { 1 }
/// }
/// ```
#[doc(alias = "AccessibilityCellInterface")]
pub trait CellInterface {
    /// How deep the element is indented, from 0.
    fn disclosure_level(&self) -> usize;
    /// The elements this one shows and hides when it is expanded and collapsed.
    fn disclosed_rows(&self) -> Vec<ElementId> {
        Vec::new()
    }
    /// The rows the cell covers, if it knows.
    fn rows(&self) -> Option<Range<usize>> {
        None
    }
    /// The columns the cell covers, if it knows.
    fn columns(&self) -> Option<Range<usize>> {
        None
    }
}
