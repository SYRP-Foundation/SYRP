//! JUCE's XML form of a `ValueTree`; the rules are in the [`juce_compat`](crate::juce_compat)
//! documentation.

use std::collections::{HashSet, VecDeque};

use syrp_loop_api::MessageThread;
use syrp_var::{Identifier, Var, VarView, XmlElement};

use crate::binary::reserved;
use crate::juce_binary::in_added_order;
use crate::juce_text::document;
use crate::persist::{Entry, install};
use crate::store::Node;
use crate::{NodeRef, StateError, StateErrorKind, Store};

/// Comes before the name of a property that holds a memory block.
const BINARY_PREFIX: &str = "base64:";
/// JUCE's own digits for memory blocks, in value order.
const DIGITS: &[u8; 64] = b".ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+";

const BAD_NAME: StateError = StateError::new(StateErrorKind::InvalidXmlName);
const BAD_XML: StateError = StateError::new(StateErrorKind::InvalidJuceXml);

/// The length in bytes, a dot, and the bits of the block, lowest first, six to a digit.
fn encode_block(bytes: &[u8]) -> String {
    let mut out = format!("{}.", bytes.len());
    for group in bytes.chunks(3) {
        let mut bits = [0; 4];
        bits[..group.len()].copy_from_slice(group);
        let bits = u32::from_le_bytes(bits);
        for digit in 0..(group.len() * 8).div_ceil(6) {
            out.push(char::from(DIGITS[(bits >> (6 * digit) & 63) as usize]));
        }
    }
    out
}

/// Reads exactly what [`encode_block`] writes.
fn decode_block(text: &str) -> Result<Vec<u8>, StateError> {
    let (len, digits) = text.split_once('.').ok_or(BAD_XML)?;
    let canonical = len == "0" || !len.starts_with(['0', '+']);
    let len: usize = len.parse().map_err(|_| BAD_XML)?;
    // Each byte needs more than one digit. Checked first, so that a forged length allocates
    // nothing and the count of digits cannot overflow.
    if !canonical || len > digits.len() || len / 3 * 4 + (len % 3 * 8).div_ceil(6) != digits.len() {
        return Err(BAD_XML);
    }
    let mut out = reserved(len)?;
    for group in digits.as_bytes().chunks(4) {
        let mut bits = 0u32;
        for (i, digit) in group.iter().enumerate() {
            let value = DIGITS.iter().position(|d| d == digit).ok_or(BAD_XML)?;
            bits |= (value as u32) << (6 * i);
        }
        let bytes = bits.to_le_bytes();
        let (used, spare) = bytes.split_at(group.len() * 6 / 8);
        if spare.iter().any(|&b| b != 0) {
            return Err(BAD_XML);
        }
        out.extend_from_slice(used);
    }
    Ok(out)
}

/// A number as JUCE writes it: 16 significant digits without trailing zeros, at least one
/// decimal, and an exponent from a million up and from 0.00001 down.
pub(crate) fn double_text(x: f64) -> String {
    if !x.is_finite() {
        let text = if x.is_nan() {
            "nan"
        } else if x > 0.0 {
            "inf"
        } else {
            "-inf"
        };
        return text.to_owned();
    }
    let rounded = format!("{:.15e}", x.abs());
    let sign = if x.is_sign_negative() { "-" } else { "" };
    let (digits, exponent) = rounded.split_once('e').unwrap_or((&rounded, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let digits: String = digits.chars().filter(|c| *c != '.').collect();
    let digits = digits.trim_end_matches('0');
    let or_zero = |s: &str| if s.is_empty() { "0" } else { s }.to_owned();
    if x != 0.0 && !(x.abs() > 1e-5 && x.abs() < 1e6) {
        let (first, rest) = digits.split_at(1);
        return format!("{sign}{first}.{}e{exponent}", or_zero(rest));
    }
    if exponent < 0 {
        let zeros = "0".repeat(exponent.unsigned_abs() as usize - 1);
        return format!("{sign}0.{zeros}{digits}");
    }
    let digits = format!("{digits:0<width$}", width = exponent as usize + 1);
    let (whole, rest) = digits.split_at(exponent as usize + 1);
    format!("{sign}{whole}.{}", or_zero(rest))
}

/// The text that JUCE's `ValueTree::toXmlString` gives for a subtree, in the
/// [module's XML layout](crate::juce_compat#xml-layout).
///
/// # Errors
/// As for [`to_xml`].
///
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// use syrp_state::{Store, juce_compat::to_xml_string};
/// let store = Store::new();
/// let root = store.create(mt, syrp_var::Identifier::new("Gain"));
/// store.set_property(mt, &root, syrp_var::Identifier::new("db"), 3.0).unwrap();
/// let text = to_xml_string(&store, &root).unwrap();
/// assert_eq!(text, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n\r\n<Gain db=\"3.0\"/>\r\n");
/// # });
/// ```
#[doc(alias = "toXmlString")]
pub fn to_xml_string(store: &Store, node: &NodeRef) -> Result<String, StateError> {
    Ok(document(&to_xml(store, node)?))
}

/// Writes a subtree as JUCE's `ValueTree::createXml` does.
///
/// Use [`to_xml_string`] for the text of a file: [`XmlElement`]'s own text has the same content
/// but breaks lines and writes characters outside ASCII differently.
///
/// # Errors
/// `SYRP-STATE-0003` for a node of another store, `SYRP-STATE-0008` for a type or property name
/// that XML does not allow, and `SYRP-STATE-0009` for an object, which JUCE writes as its memory
/// address.
///
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// use syrp_state::{Store, juce_compat::to_xml};
/// use syrp_var::Identifier;
/// let store = Store::new();
/// let root = store.create(mt, Identifier::new("Gain"));
/// store.set_property(mt, &root, Identifier::new("db"), 3.0).unwrap();
/// assert_eq!(to_xml(&store, &root).unwrap().string_attribute("db"), Some("3.0"));
/// # });
/// ```
#[doc(alias = "createXml")]
pub fn to_xml(store: &Store, node: &NodeRef) -> Result<XmlElement, StateError> {
    let mut stack = vec![(store.own(node)?, false)];
    let inner = store.rc().borrow();
    // Parents are assembled after their children, without borrowing into a growing tree.
    let mut built = Vec::<XmlElement>::new();
    while let Some((key, visited)) = stack.pop() {
        let slot = inner.node(key);
        if !visited {
            stack.push((key, true));
            stack.extend(slot.children.iter().rev().map(|&c| (c, false)));
            continue;
        }
        let mut xml = element(slot)?;
        for child in built.drain(built.len() - slot.children.len()..) {
            xml.add_child_element(child);
        }
        built.push(xml);
    }
    Ok(built.pop().expect("one root"))
}

/// A node without its children.
fn element(node: &Node) -> Result<XmlElement, StateError> {
    let mut xml = XmlElement::new(node.node_type.as_str()).map_err(|_| BAD_NAME)?;
    for (name, value) in in_added_order(node) {
        let text = match value.as_view() {
            VarView::Double(x) => double_text(x),
            VarView::Undefined => "undefined".to_owned(),
            VarView::Array(_) => "[Array]".to_owned(),
            VarView::Object(_) => {
                return Err(StateError::new(StateErrorKind::UnsupportedXmlValue));
            }
            VarView::Binary(bytes) => {
                if name.is_empty() {
                    return Err(BAD_NAME);
                }
                xml.set_attribute(format!("{BINARY_PREFIX}{name}"), encode_block(bytes))
                    .map_err(|_| BAD_NAME)?;
                continue;
            }
            _ => value.to_text(),
        };
        xml.set_attribute(name.as_str(), text)
            .map_err(|_| BAD_NAME)?;
    }
    Ok(xml)
}

/// Reads what JUCE's `ValueTree::createXml` made into a new detached subtree.
///
/// Every property is a string, as it is in JUCE, except memory blocks. Text between elements is
/// ignored. No log or undo records are made.
///
/// # Errors
/// `SYRP-STATE-0030` for a memory block with a length that is not as JUCE writes one, or an
/// element that gives the same property as a memory block and as text.
///
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// use syrp_state::{Store, juce_compat::from_xml};
/// use syrp_var::{Identifier, Var, XmlDocument};
/// let store = Store::new();
/// let xml = XmlDocument::parse(r#"<Gain db="3.0" base64:ir="2.VrC"/>"#).unwrap();
/// let root = from_xml(&store, mt, &xml).unwrap();
/// let property = |name| store.property(&root, Identifier::new(name)).unwrap();
/// assert_eq!(property("db"), Some(Var::from("3.0")));
/// assert_eq!(property("ir"), Some(Var::from_bytes([0x16, 0x3b])));
/// # });
/// ```
#[doc(alias = "fromXml")]
pub fn from_xml(
    store: &Store,
    _mt: &MessageThread<'_>,
    xml: &XmlElement,
) -> Result<NodeRef, StateError> {
    let mut queue = VecDeque::from([(xml, 0)]);
    let mut entries = Vec::new();
    while let Some((element, parent)) = queue.pop_front() {
        let before = queue.len();
        queue.extend(element.child_elements().map(|child| (child, entries.len())));
        let mut props = Vec::with_capacity(element.num_attributes());
        let mut seen = HashSet::new();
        for attribute in element.attributes() {
            let (name, text) = (attribute.name(), attribute.value());
            let (name, value) = match name.strip_prefix(BINARY_PREFIX) {
                // Without a length JUCE keeps the attribute as it is.
                Some(name) if text.contains('.') => (name, Var::from_bytes(decode_block(text)?)),
                _ => (name, Var::from(text)),
            };
            if name.is_empty() || !seen.insert(name) {
                return Err(BAD_XML);
            }
            props.push((Identifier::new(name), value));
        }
        entries.push(Entry {
            ty: Identifier::new(element.tag_name()),
            props,
            children: queue.len() - before,
            parent,
        });
    }
    Ok(install(store, entries))
}
