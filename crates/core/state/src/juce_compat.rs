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
//! `edge_cases.json`). The store keeps that order for this module alone: a tree that went through
//! [`persist`](crate::persist) or a full sync message has its new properties in another order, so
//! JUCE's files written from it list them differently.
//!
//! The compressed form is the same bytes in a zlib container (`gzip` of every step), although
//! JUCE's function names say GZIP.
//!
//! # XML layout
//! An element per node, named after its type, with an attribute per property in the order they
//! were added. The text of a value is:
//!
//! | Value | Text | Step |
//! |---|---|---|
//! | void | empty | `void` |
//! | undefined | `undefined` | `undefined` |
//! | `int`, `int64` | decimal | `ints`, `int64s` |
//! | true, false | `1`, `0` | `bool_true`, `bool_false` |
//! | `double` | 16 significant digits without trailing zeros, but at least one decimal; with an exponent from 1,000,000 up (`1.0e6`) and from 0.00001 down | `doubles`, `double_text_thresholds` |
//! | infinity, NaN | `inf`, `-inf`, `nan` | `doubles_special` |
//! | array | `[Array]` | `array_mixed` |
//! | memory block | in the attribute `base64:name`: the length, a dot, and the bits, lowest first, six to a digit of `.A-Za-z0-9+` | `binary_one` |
//!
//! `& < > "` are written as entities, and everything else that is not printable ASCII as a
//! decimal reference (`strings_xml`, `strings_unicode`). Between tags, line ends stay as they are
//! (`text_unicode` in `line_wrapping.json`).
//!
//! The text starts with a declaration and an empty line. Lines end in CR LF, and a level is
//! indented by two spaces (`three_levels`). An attribute goes on a new line, under the end of the
//! tag name, when the line already has more than 60 bytes after that column (the `wrap_` steps of
//! `line_wrapping.json`). An element directly after text stays on its line, and so does an end
//! tag (`nested_text`).
//!
//! # Settings files
//! With [`StorageFormat::JuceXml`](crate::StorageFormat), `JuceBinary` or `JuceCompressedBinary`, a
//! [`PropertiesFile`](crate::PropertiesFile) saves what JUCE's `PropertiesFile` saves. The steps
//! are in `properties_files.json` and `edge_cases.json`. With the feature on, JUCE's files are
//! recognised whatever format the options name, so a JUCE user's settings open in a program that
//! then saves them in a Syrp format.
//!
//! - Binary: `PROP`, the number of properties as a 32-bit number, then each key and value as text
//!   (`order`).
//! - Compressed: `CPRP`, then all of that but `PROP` in a zlib container (`one`).
//! - XML: a `PROPERTIES` element with a `<VALUE name="key" val="value"/>` for each (`order`), laid
//!   out as above. A value that is itself XML is put inside `VALUE` as an element (`xml_value`),
//!   so it loses its comments, declaration and spacing (`set_nearly_xml`). It is read back as one
//!   line.
//!
//! When reading, a key that comes twice keeps its place and takes the last value
//! (`load_xml_name_twice`, `load_bin_key_twice`), and an entry without a key is skipped
//! (`load_xml_no_name`). In XML, other elements and attributes are ignored
//! (`load_xml_other_tags`), an element or text inside `VALUE` comes before `val`
//! (`load_xml_val_and_child`), and no value at all is an empty one (`load_xml_no_val`).
//!
//! Syrp differs in three ways. JUCE also nests text that only starts like XML, such as `<3` or
//! `<A/>x`, and loses the rest of it (`set_nearly_xml`); here it stays text. A file that is cut
//! off, empty or not UTF-8 is invalid here, while JUCE reads what it can. And the root element
//! must be in capitals, because `properties` is Syrp's own layout.
//!
//! # What does not survive
//! - An object is written as void, as JUCE writes it (`object`, `object_between`).
//! - JUCE reads an undefined value as void. Syrp keeps it undefined, so that writing it again
//!   gives the same bytes.
//! - From XML every property is a string, as in JUCE, except memory blocks. Arrays are lost, and
//!   a string property whose own name starts with `base64:` may be read as a memory block
//!   (`name_base64_prefix`).
//! - Objects cannot be written as XML. JUCE writes their memory address.
//! - Writing a name that XML does not allow is an error. JUCE writes them, and reads back a name
//!   that starts with a digit (`name_with_digit_first`) but not one with a space
//!   (`name_with_space`).
//! - XML with digit-first names is read when parsed with
//!   [`XmlDocument::allow_juce_names`](syrp_var::XmlDocument::allow_juce_names), as the settings
//!   file readers do. Parse JUCE XML that way before [`from_xml`].
//! - Names outside ASCII are kept, although JUCE cannot read back the ones it wrote
//!   (`names_unicode`).
//!
//! # Damaged data
//! JUCE makes something of almost any bytes: it skips an unknown kind, keeps the last of two
//! properties with one name, and returns half a tree for half a file (the `bin_` steps of
//! `edge_cases.json`). Here all of those are errors, so that a damaged session is noticed. Bytes
//! after the end of the tree are ignored, as in JUCE. So is text between XML elements. A
//! `base64:` attribute without a length keeps its name and text (`xml_base64_no_count`); one whose
//! length does not fit its digits is an error, where JUCE pads or cuts (`xml_base64_count_only`).

pub use crate::juce_binary::{read_binary, read_binary_gzip, write_binary, write_binary_gzip};
pub use crate::juce_xml::{from_xml, to_xml, to_xml_string};
