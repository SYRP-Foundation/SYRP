//! JUCE's own `ValueTree` layouts, so that a ported plugin or application keeps the sessions its
//! users saved with JUCE. Needs the `juce-compat` cargo feature.
//!
//! Use [`persist`](crate::persist) for new data. This module is only for bytes that JUCE wrote or
//! has to read.
//!
//! # Where the layout comes from
//! JUCE does not document it. Every rule here was worked out from the bytes that JUCE 9.0.4 wrote
//! for the trees in `parity/scenarios/state/formats/write_trees.json`, by the step named in the
//! last column. The tests compare against those outputs.
//!
//! # Binary layout
//! Fixed-width numbers are little-endian. *Text* is UTF-8 followed by a zero byte. A *count* is
//! one byte saying how many bytes follow (0 to 4), then the number in that many bytes, with no
//! more than it needs: 0 is `00`, 127 is `01 7f`, 128 is `01 80` and 256 is `02 00 01`.
//!
//! A node is its type as text, a count of properties, each property's name as text and its
//! value, a count of children, and the children in the same form.
//!
//! A value is a count of the bytes after it, then a kind byte and the data:
//!
//! | Kind | Value | Data | Step |
//! |---|---|---|---|
//! | none | void | none: the count is 0 and there is no kind byte | `void` |
//! | 1 | `int` | 4 bytes | `ints` |
//! | 2, 3 | true, false | none | `bool_true`, `bool_false` |
//! | 4 | `double` | 8 bytes, IEEE 754 bits | `double_one` |
//! | 5 | string | text | `string_a`, `string_empty` |
//! | 6 | `int64` | 8 bytes | `int64s` |
//! | 7 | array | a count, then that many values | `array_mixed` |
//! | 8 | memory block | the bytes | `binary_one` |
//! | 9 | undefined | none | `undefined` |
//!
//! Properties are in the order in which they were added to the node (`order_added`). Setting one
//! again keeps its place (`order_set_again`); removing and adding it moves it to the end
//! (`order_removed_and_added`), and so does undoing a removal (`undo_removal` in
//! `edge_cases.json`). The store keeps that order for this module alone.
//!
//! # What does not survive
//! - An object is written as void, as JUCE writes it (`object`, `object_between`).
//! - JUCE reads an undefined value as void. Syrp keeps it undefined, so that writing it again
//!   gives the same bytes.
//!
//! # Damaged data
//! JUCE makes something of almost any bytes: it skips an unknown kind, keeps the last of two
//! properties with one name, and returns half a tree for half a file (the `bin_` steps of
//! `edge_cases.json`). Here all of those are errors, so that a damaged session is noticed. Bytes
//! after the end of the tree are ignored, as in JUCE.

pub use crate::juce_binary::{read_binary, write_binary};
