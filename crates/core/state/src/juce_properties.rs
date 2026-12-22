//! JUCE's own layouts of a settings file; the rules are in the
//! [`juce_compat`](crate::juce_compat) documentation.

use std::collections::HashMap;

use syrp_var::{VarError, XmlDocument, XmlElement};

use crate::juce_binary::{deflate, inflate};
use crate::juce_text::{document, single_line};
use crate::properties_format::{INVALID, MAX_BYTES, too_long};
use crate::property_set::Pairs;
use crate::{StateError, StateErrorKind, StreamError};

const MAGIC: &[u8] = b"PROP";
const COMPRESSED_MAGIC: &[u8] = b"CPRP";
const ROOT_TAG: &str = "PROPERTIES";
const VALUE_TAG: &str = "VALUE";
const NAME: &str = "name";
const VALUE: &str = "val";
/// The compression level JUCE uses for these files.
const LEVEL: u32 = 9;

const UNSUPPORTED: StateError = StateError::new(StateErrorKind::UnsupportedJuceValue);

pub(crate) fn encode_binary(pairs: &Pairs) -> Result<Vec<u8>, StateError> {
    Ok([MAGIC, &body(pairs)?].concat())
}

pub(crate) fn encode_compressed(pairs: &Pairs) -> Result<Vec<u8>, StreamError> {
    let packed = deflate(&body(pairs)?, Some(LEVEL))?;
    Ok([COMPRESSED_MAGIC, &packed].concat())
}

/// The count and the texts, which follow either magic word.
fn body(pairs: &Pairs) -> Result<Vec<u8>, StateError> {
    check_text(pairs)?;
    let count = i32::try_from(pairs.len()).map_err(|_| UNSUPPORTED)?;
    let mut out = count.to_le_bytes().to_vec();
    for text in pairs.iter().flat_map(|(key, value)| [key, value]) {
        out.extend_from_slice(text.as_bytes());
        out.push(0);
    }
    too_long(out.len())?;
    Ok(out)
}

/// A JUCE string ends at the first zero character.
fn check_text(pairs: &Pairs) -> Result<(), StateError> {
    let zero = |(key, value): &(String, String)| key.contains('\0') || value.contains('\0');
    if pairs.iter().any(zero) {
        return Err(UNSUPPORTED);
    }
    Ok(())
}

pub(crate) fn encode_xml(pairs: &Pairs) -> Result<Vec<u8>, StateError> {
    check_text(pairs)?;
    let mut root = element(ROOT_TAG);
    for (key, value) in pairs {
        let mut child = element(VALUE_TAG);
        set(&mut child, NAME, key);
        match as_element(value) {
            Some(nested) => child.add_child_element(nested),
            None => set(&mut child, VALUE, value),
        }
        root.add_child_element(child);
    }
    Ok(document(&root).into_bytes())
}

fn element(tag: &str) -> XmlElement {
    XmlElement::new(tag).expect("a constant XML name")
}

fn set(element: &mut XmlElement, name: &str, value: &str) {
    (element.set_attribute(name, value)).expect("a constant XML name");
}

/// The element that a value is the text of. JUCE nests those instead of escaping them.
fn as_element(value: &str) -> Option<XmlElement> {
    if !value.trim_start().starts_with('<') {
        return None;
    }
    XmlDocument::new(value)
        .allow_juce_names(true)
        .document_element()
        .ok()
}

/// Parses a file that JUCE wrote, whose names may start with a digit.
pub(crate) fn parse_bytes(bytes: &[u8]) -> Result<XmlElement, VarError> {
    XmlDocument::from_bytes(bytes)
        .allow_juce_names(true)
        .document_element()
}

/// Reads JUCE's two binary layouts, or gives `None` for anything else.
pub(crate) fn decode_binary(bytes: &[u8]) -> Option<Result<Pairs, StateError>> {
    if let Some(body) = bytes.strip_prefix(MAGIC) {
        return Some(decode_body(body));
    }
    let packed = bytes.strip_prefix(COMPRESSED_MAGIC)?;
    let body = inflate(packed, MAX_BYTES).map_err(|e| match e.kind() {
        // The function is shared with the tree layouts, which have their own code.
        StateErrorKind::InvalidBinary => INVALID,
        _ => e,
    });
    Some(body.and_then(|body| decode_body(&body)))
}

fn decode_body(body: &[u8]) -> Result<Pairs, StateError> {
    let (count, mut rest) = body.split_first_chunk().ok_or(INVALID)?;
    let count = u32::try_from(i32::from_le_bytes(*count)).map_err(|_| INVALID)?;
    let mut text = || {
        let end = rest.iter().position(|&b| b == 0).ok_or(INVALID)?;
        let text = std::str::from_utf8(&rest[..end]).map_err(|_| INVALID)?;
        rest = &rest[end + 1..];
        Ok(text.to_owned())
    };
    let mut merged = Merged::default();
    // A forged count ends at the first text that is missing.
    for _ in 0..count {
        merged.add(text()?, text()?);
    }
    Ok(merged.pairs)
}

/// Reads JUCE's XML layout, or gives `None` for any other root element.
pub(crate) fn decode_xml(xml: &XmlElement) -> Option<Pairs> {
    if !xml.has_tag_name(ROOT_TAG) {
        return None;
    }
    let mut merged = Merged::default();
    for entry in xml.child_elements().filter(|e| e.has_tag_name(VALUE_TAG)) {
        let value = match entry.child(0) {
            Some(first) => match first.as_element() {
                Some(nested) => single_line(nested),
                None => first.as_text().unwrap_or_default().to_owned(),
            },
            None => entry.string_attribute_or(VALUE, "").to_owned(),
        };
        merged.add(entry.string_attribute_or(NAME, "").to_owned(), value);
    }
    Some(merged.pairs)
}

/// Pairs without empty keys, in which a repeated key keeps its place and takes the last value.
#[derive(Default)]
struct Merged {
    pairs: Pairs,
    places: HashMap<String, usize>,
}

impl Merged {
    fn add(&mut self, key: String, value: String) {
        if let Some(&place) = self.places.get(&key) {
            self.pairs[place].1 = value;
        } else if !key.is_empty() {
            self.places.insert(key.clone(), self.pairs.len());
            self.pairs.push((key, value));
        }
    }
}
