//! Native XML and JSON persistence for detached subtrees.
//!
//! XML uses tags and attributes. JSON uses an array in breadth-first order so even
//! a very deep tree needs only three levels of JSON containers outside its values.
//! Each entry has a string `type`, a `properties` object and an ordered `children`
//! array of zero-based indices. The root is entry zero. Reading the child lists in
//! order must yield exactly 1 through the last index, once each.
//!
//! ```json
//! [{"type":"Root","properties":{},"children":[1]},
//!  {"type":"Voice","properties":{"gain":0.5},"children":[]}]
//! ```
//!
//! Both readers build new nodes without log entries or undo records. Attach the
//! returned root explicitly to include the change in an undo transaction.

use std::rc::Rc;

use syrp_loop_api::MessageThread;
use syrp_var::{DynamicObject, Identifier, Var, XmlElement, json};

use crate::store::Node;
use crate::{NodeRef, StateError, StateErrorKind, Store};

fn ordered(node: &Node) -> Vec<&(Identifier, Var)> {
    let mut props: Vec<_> = node.props.iter().collect();
    props.sort_unstable_by(|a, b| a.0.cmp_text(b.0));
    props
}

/// Writes the node type as a tag and scalar properties as attributes using
/// [`Var::to_text`]. XML loses property types. Invalid names and array, object
/// or binary values are errors.
///
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// let store = syrp_state::Store::new();
/// let root = store.create(mt, syrp_var::Identifier::new("Root"));
/// assert_eq!(syrp_state::persist::to_xml(&store, &root).unwrap().tag_name(), "Root");
/// # });
/// ```
pub fn to_xml(store: &Store, node: &NodeRef) -> Result<XmlElement, StateError> {
    let root = store.own(node)?;
    let inner = store.rc().borrow();
    // Assemble parents after their children, without borrowing into a growing XML tree.
    let mut stack = vec![(root, false)];
    let mut built = Vec::<XmlElement>::new();
    let invalid = StateError::new(StateErrorKind::InvalidXmlName);
    while let Some((key, visited)) = stack.pop() {
        let slot = inner.node(key);
        if !visited {
            stack.push((key, true));
            stack.extend(slot.children.iter().rev().map(|&c| (c, false)));
            continue;
        }
        let mut xml = XmlElement::new(slot.node_type.as_str()).map_err(|_| invalid)?;
        for (name, value) in ordered(slot) {
            if value.is_array() || value.is_object() || value.is_binary() {
                return Err(StateError::new(StateErrorKind::UnsupportedXmlValue));
            }
            xml.set_attribute(name.as_str(), value.to_text())
                .map_err(|_| invalid)?;
        }
        for child in built.drain(built.len() - slot.children.len()..) {
            xml.add_child_element(child);
        }
        built.push(xml);
    }
    Ok(built.pop().expect("one root"))
}

// Validated breadth-first input. Keep parsing separate so even a malformed last
// entry cannot leave partial nodes in the store.
struct Entry {
    ty: Identifier,
    props: Vec<(Identifier, Var)>,
    children: usize,
}

fn install(store: &Store, entries: Vec<Entry>) -> NodeRef {
    let mut inner = store.rc().borrow_mut();
    let mut keys = Vec::with_capacity(entries.len());
    let mut counts = Vec::with_capacity(entries.len());
    for mut entry in entries {
        entry.props.sort_unstable_by_key(|p| p.0);
        counts.push(entry.children);
        keys.push(inner.nodes.insert(Node {
            node_type: entry.ty,
            props: entry.props,
            children: Vec::with_capacity(entry.children),
            parent: None,
            refs: 1, // Root handle or the incoming parent link.
        }));
    }
    let mut next = 1;
    for (&parent, count) in keys.iter().zip(counts) {
        for &child in &keys[next..next + count] {
            inner.node_mut(child).parent = Some(parent);
            inner.node_mut(parent).children.push(child);
        }
        next += count;
    }
    NodeRef::adopt(store.rc(), keys[0])
}

/// Reads attributes as string properties and ignores text children.
///
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// let store = syrp_state::Store::new();
/// let xml = syrp_var::XmlDocument::parse("<Root>text</Root>").unwrap();
/// let root = syrp_state::persist::from_xml(&store, mt, &xml).unwrap();
/// assert_eq!(store.num_children(&root).unwrap(), 0);
/// # });
/// ```
pub fn from_xml(
    store: &Store,
    _mt: &MessageThread<'_>,
    xml: &XmlElement,
) -> Result<NodeRef, StateError> {
    let mut queue = std::collections::VecDeque::from([xml]);
    let mut entries = Vec::new();
    while let Some(element) = queue.pop_front() {
        let before = queue.len();
        queue.extend(element.child_elements());
        entries.push(Entry {
            ty: Identifier::new(element.tag_name()),
            props: element
                .attributes()
                .map(|a| (Identifier::new(a.name()), Var::from(a.value())))
                .collect(),
            children: queue.len() - before,
        });
    }
    Ok(install(store, entries))
}

fn validate(value: &Var) -> Result<(), StateError> {
    let mut pending = vec![(value.clone(), 3)];
    while let Some((v, depth)) = pending.pop() {
        if v.is_binary() {
            return Err(StateError::new(StateErrorKind::BinaryJsonValue));
        }
        if depth >= json::MAX_DEPTH && (v.is_object() || v.is_array()) {
            return Err(StateError::new(StateErrorKind::JsonTooDeep));
        }
        if let Some(items) = v.as_array() {
            pending.extend(items.iter().map(|item| (item.clone(), depth + 1)));
        } else if let Some(obj) = v.as_object() {
            pending.extend(
                obj.properties()
                    .iter()
                    .map(|(_, item)| (item.clone(), depth + 1)),
            );
        }
    }
    Ok(())
}

/// Builds the [module's JSON layout](self) with properties in lexical order.
/// Values are cloned as [`Var`]s (objects stay shared). Binary values, cycles and
/// nesting beyond [`json::MAX_DEPTH`] are rejected, including inside properties.
///
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// let store = syrp_state::Store::new();
/// let root = store.create(mt, syrp_var::Identifier::new("Root"));
/// assert_eq!(syrp_state::persist::to_json(&store, &root).unwrap().as_array().unwrap().len(), 1);
/// # });
/// ```
pub fn to_json(store: &Store, node: &NodeRef) -> Result<Var, StateError> {
    let mut keys = vec![store.own(node)?];
    let inner = store.rc().borrow();
    let mut rows = Vec::new();
    while rows.len() < keys.len() {
        let slot = inner.node(keys[rows.len()]);
        let props = Rc::new(DynamicObject::new());
        for &(name, ref value) in ordered(slot) {
            validate(value)?;
            props.set_property(name, value.clone());
        }
        let first = keys.len();
        keys.extend_from_slice(&slot.children);
        let children: Vec<_> = (first..keys.len()).map(|i| Var::from(i as i64)).collect();
        let row = Rc::new(DynamicObject::new());
        row.set_property(Identifier::new("type"), slot.node_type.as_str());
        row.set_property(Identifier::new("properties"), Var::from(props));
        row.set_property(Identifier::new("children"), Var::from(children));
        rows.push(Var::from(row));
    }
    Ok(Var::from(rows))
}

/// Formats [`to_json`] using [`json`]'s mapping. Undefined and non-finite numbers
/// become null, and small integers parse back as i32 regardless of original width.
///
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// use syrp_var::{Identifier, json::Format};
/// let store = syrp_state::Store::new();
/// let root = store.create(mt, Identifier::new("Root"));
/// let text = syrp_state::persist::to_json_string(&store, &root, Format::Compact).unwrap();
/// assert_eq!(text, r#"[{"type":"Root","properties":{},"children":[]}]"#);
/// # });
/// ```
pub fn to_json_string(
    store: &Store,
    node: &NodeRef,
    format: json::Format,
) -> Result<String, StateError> {
    json::to_string(&to_json(store, node)?, format)
        .map_err(|_| StateError::new(StateErrorKind::JsonTooDeep))
}

/// Reads a [`to_json`] array. Invalid links, missing members and extra members
/// are errors. Object-valued properties share their objects with the input.
///
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// let store = syrp_state::Store::new();
/// let data = syrp_var::json::parse(r#"[{"type":"N","properties":{},"children":[]}]"#).unwrap();
/// let root = syrp_state::persist::from_json(&store, mt, &data).unwrap();
/// assert!(store.parent(&root).unwrap().is_none());
/// # });
/// ```
pub fn from_json(
    store: &Store,
    _mt: &MessageThread<'_>,
    data: &Var,
) -> Result<NodeRef, StateError> {
    let invalid = StateError::new(StateErrorKind::InvalidJsonTree);
    let rows = data.as_array().ok_or(invalid)?;
    let mut entries = Vec::with_capacity(rows.len());
    let mut next = 1;
    for (i, row) in rows.iter().enumerate() {
        let obj = row.as_object().ok_or(invalid)?;
        if i >= next || obj.property_count() != 3 {
            return Err(invalid);
        }
        let ty = obj.get_property(Identifier::new("type"));
        let props = obj.get_property(Identifier::new("properties"));
        let children = obj.get_property(Identifier::new("children"));
        let children = children.as_array().ok_or(invalid)?;
        for index in children {
            if next >= rows.len()
                || !(index.is_i32() || index.is_i64())
                || usize::try_from(index.as_i64()) != Ok(next)
            {
                return Err(invalid);
            }
            next += 1;
        }
        let mut values = Vec::new();
        for (name, value) in props.as_object().ok_or(invalid)?.properties().iter() {
            validate(value)?;
            values.push((name, value.clone()));
        }
        entries.push(Entry {
            ty: Identifier::new(ty.as_str().ok_or(invalid)?),
            props: values,
            children: children.len(),
        });
    }
    if next != rows.len() {
        return Err(invalid);
    }
    Ok(install(store, entries))
}
