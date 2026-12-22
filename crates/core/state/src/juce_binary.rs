//! JUCE's binary `ValueTree` layout; the rules are in the [`juce_compat`](crate::juce_compat)
//! documentation.

use std::collections::HashSet;
use std::io::{Read, Write};

use syrp_io::{
    GzipCompressorOutputStream, GzipDecompressorInputStream, GzipFormat, IoError,
    MemoryInputStream, MemoryOutputStream,
};
use syrp_loop_api::MessageThread;
use syrp_var::{Identifier, Var, VarView};

use crate::binary::reserved;
use crate::persist::{Entry, MAX_VALUE_DEPTH, ReadLimits, install};
use crate::store::Node;
use crate::{NodeRef, StateError, StateErrorKind, Store, StreamError};

const INT: u8 = 1;
const TRUE: u8 = 2;
const FALSE: u8 = 3;
const DOUBLE: u8 = 4;
const STRING: u8 = 5;
const INT64: u8 = 6;
const ARRAY: u8 = 7;
const BINARY: u8 = 8;
const UNDEFINED: u8 = 9;

/// The fewest bytes a node can take: a one-letter type and two zero counts.
const MIN_NODE_LEN: usize = 4;
/// The fewest bytes a property can take: a one-letter name and a void value.
const MIN_PROPERTY_LEN: usize = 3;

const INVALID: StateError = StateError::new(StateErrorKind::InvalidBinary);
const LIMIT: StateError = StateError::new(StateErrorKind::ReadLimitExceeded);
const UNSUPPORTED: StateError = StateError::new(StateErrorKind::UnsupportedJuceValue);

/// A node's properties in the order they were added.
pub(crate) fn in_added_order(node: &Node) -> Vec<&(Identifier, Var)> {
    let mut props: Vec<_> = node.added.iter().zip(&node.props).collect();
    props.sort_unstable_by_key(|(added, _)| **added);
    props.into_iter().map(|(_, prop)| prop).collect()
}

fn put_count(out: &mut Vec<u8>, n: usize) -> Result<(), StateError> {
    // JUCE's counts are of type `int`.
    let n = i32::try_from(n).map_err(|_| UNSUPPORTED)?;
    let bytes = n.to_le_bytes();
    let len = bytes.iter().rposition(|&b| b != 0).map_or(0, |at| at + 1);
    out.push(len as u8);
    out.extend_from_slice(&bytes[..len]);
    Ok(())
}

/// Appends text that ends in a zero byte, so it cannot hold one.
fn put_text(out: &mut Vec<u8>, text: &str) -> Result<(), StateError> {
    if text.as_bytes().contains(&0) {
        return Err(UNSUPPORTED);
    }
    out.extend_from_slice(text.as_bytes());
    out.push(0);
    Ok(())
}

fn put_name(out: &mut Vec<u8>, name: Identifier) -> Result<(), StateError> {
    if name.is_empty() {
        return Err(UNSUPPORTED);
    }
    put_text(out, name.as_str())
}

/// Appends a kind byte and its data after their length.
fn put_sized(out: &mut Vec<u8>, kind: u8, data: &[u8]) -> Result<(), StateError> {
    put_count(out, data.len() + 1)?;
    out.push(kind);
    out.extend_from_slice(data);
    Ok(())
}

fn put_value(out: &mut Vec<u8>, value: &Var) -> Result<(), StateError> {
    // Each open array: its items still to write, last first, and the data written so far. An
    // array's length comes before its items, so they are gathered first.
    let mut open: Vec<(Vec<Var>, Vec<u8>)> = Vec::new();
    let mut next = Some(value.clone());
    loop {
        if let Some(value) = next.take() {
            if let VarView::Array(items) = value.as_view() {
                if open.len() >= MAX_VALUE_DEPTH {
                    return Err(StateError::new(StateErrorKind::ValueTooDeep));
                }
                let mut data = Vec::new();
                put_count(&mut data, items.len())?;
                open.push((items.iter().rev().cloned().collect(), data));
            } else {
                let out = open.last_mut().map_or(&mut *out, |(_, data)| data);
                put_scalar(out, &value)?;
            }
        }
        let Some((items, _)) = open.last_mut() else {
            return Ok(());
        };
        next = items.pop();
        if next.is_none()
            && let Some((_, data)) = open.pop()
        {
            let out = open.last_mut().map_or(&mut *out, |(_, data)| data);
            put_sized(out, ARRAY, &data)?;
        }
    }
}

fn put_scalar(out: &mut Vec<u8>, value: &Var) -> Result<(), StateError> {
    match value.as_view() {
        VarView::Undefined => put_sized(out, UNDEFINED, &[]),
        VarView::Bool(b) => put_sized(out, if b { TRUE } else { FALSE }, &[]),
        VarView::Int(n) => put_sized(out, INT, &n.to_le_bytes()),
        VarView::Int64(n) => put_sized(out, INT64, &n.to_le_bytes()),
        VarView::Double(x) => put_sized(out, DOUBLE, &x.to_le_bytes()),
        VarView::Binary(bytes) => put_sized(out, BINARY, bytes),
        VarView::Str(text) => {
            let mut data = Vec::with_capacity(text.len() + 1);
            put_text(&mut data, text)?;
            put_sized(out, STRING, &data)
        }
        VarView::Void | VarView::Object(_) => put_count(out, 0),
        // `VarView` is non-exhaustive: never write a new variant as something else.
        _ => Err(UNSUPPORTED),
    }
}

/// Writes a subtree as JUCE's `ValueTree::writeToStream` does, in the
/// [module's binary layout](crate::juce_compat#binary-layout).
///
/// An object is written as void, as JUCE does, so check for objects first if losing them matters.
///
/// # Errors
/// `SYRP-STATE-0003` for a node of another store, `SYRP-STATE-0016` for arrays nested deeper
/// than [`MAX_VALUE_DEPTH`], and `SYRP-STATE-0029` for what the layout cannot hold: an empty type
/// or property name, a zero character in a name or string, or 2 GiB or more in one value.
///
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// use syrp_state::{Store, juce_compat::write_binary};
/// use syrp_var::Identifier;
/// let store = Store::new();
/// let root = store.create(mt, Identifier::new("T"));
/// store.set_property(mt, &root, Identifier::new("p"), 1).unwrap();
/// let bytes = write_binary(&store, &root).unwrap();
/// assert_eq!(bytes, b"T\0\x01\x01p\0\x01\x05\x01\x01\0\0\0\0");
/// # });
/// ```
#[doc(alias = "writeToStream")]
pub fn write_binary(store: &Store, node: &NodeRef) -> Result<Vec<u8>, StateError> {
    let mut stack = vec![store.own(node)?];
    let inner = store.rc().borrow();
    let mut out = Vec::new();
    while let Some(key) = stack.pop() {
        let slot = inner.node(key);
        put_name(&mut out, slot.node_type)?;
        put_count(&mut out, slot.props.len())?;
        for (name, value) in in_added_order(slot) {
            put_name(&mut out, *name)?;
            put_value(&mut out, value)?;
        }
        put_count(&mut out, slot.children.len())?;
        stack.extend(slot.children.iter().rev());
    }
    Ok(out)
}

/// [`write_binary`] in a zlib container, which JUCE's `ValueTree::readFromGZIPData` reads.
///
/// The compressed bytes may differ from JUCE's, because they depend on the compressor; what they
/// unpack to does not.
///
/// # Errors
/// [`StreamError::State`] as for [`write_binary`], or [`StreamError::Io`] from the compressor.
///
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// use syrp_state::{Store, juce_compat::{read_binary_gzip, write_binary_gzip}, persist::ReadLimits};
/// let store = Store::new();
/// let root = store.create(mt, syrp_var::Identifier::new("Root"));
/// let bytes = write_binary_gzip(&store, &root).unwrap();
/// let copy = read_binary_gzip(&store, mt, &bytes, ReadLimits::new()).unwrap();
/// assert!(store.is_equivalent(&root, &copy).unwrap());
/// # });
/// ```
pub fn write_binary_gzip(store: &Store, node: &NodeRef) -> Result<Vec<u8>, StreamError> {
    deflate(&write_binary(store, node)?, None)
}

/// Packs `bytes` in a zlib container.
pub(crate) fn deflate(bytes: &[u8], level: Option<u32>) -> Result<Vec<u8>, StreamError> {
    let out = MemoryOutputStream::new();
    let mut packer = GzipCompressorOutputStream::with_options(out, level, GzipFormat::Zlib);
    packer.write_all(bytes).map_err(IoError::from)?;
    Ok(packer.finish()?.data().to_vec())
}

/// Unpacks a zlib container of at most `max_bytes`.
pub(crate) fn inflate(bytes: &[u8], max_bytes: usize) -> Result<Vec<u8>, StateError> {
    let source = MemoryInputStream::new(bytes);
    let zlib = GzipDecompressorInputStream::new(source, GzipFormat::Zlib);
    let mut plain = Vec::new();
    zlib.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut plain)
        .map_err(|_| INVALID)?;
    if plain.len() > max_bytes {
        return Err(LIMIT);
    }
    Ok(plain)
}

struct Reader<'a> {
    rest: &'a [u8],
    /// How many more nodes and values the limits allow.
    nodes: usize,
    values: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], StateError> {
        let (head, rest) = self.rest.split_at_checked(n).ok_or(INVALID)?;
        self.rest = rest;
        Ok(head)
    }

    /// Reads a count in the only form JUCE writes it.
    fn count(&mut self) -> Result<usize, StateError> {
        let len = usize::from(self.take(1)?[0]);
        let bytes = self.take(len)?;
        let mut n = [0; 4];
        n.get_mut(..len).ok_or(INVALID)?.copy_from_slice(bytes);
        if bytes.last() == Some(&0) {
            return Err(INVALID);
        }
        usize::try_from(i32::from_le_bytes(n)).map_err(|_| INVALID)
    }

    /// Reads the number of items that follow, each at least `min_len` bytes long.
    fn items(&mut self, min_len: usize) -> Result<usize, StateError> {
        let n = self.count()?;
        if n > self.rest.len() / min_len {
            return Err(INVALID);
        }
        Ok(n)
    }

    fn values(&mut self, min_len: usize) -> Result<usize, StateError> {
        let n = self.items(min_len)?;
        self.values = self.values.checked_sub(n).ok_or(LIMIT)?;
        Ok(n)
    }

    fn text(&mut self) -> Result<&'a str, StateError> {
        let len = self.rest.iter().position(|&b| b == 0).ok_or(INVALID)?;
        let text = self.take(len)?;
        self.take(1)?;
        std::str::from_utf8(text).map_err(|_| INVALID)
    }

    fn name(&mut self) -> Result<&'a str, StateError> {
        let name = self.text()?;
        if name.is_empty() {
            return Err(INVALID);
        }
        Ok(name)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], StateError> {
        let (head, rest) = self.rest.split_first_chunk().ok_or(INVALID)?;
        self.rest = rest;
        Ok(*head)
    }

    fn value(&mut self) -> Result<Var, StateError> {
        // Each open array: its items so far, how many are still to come, and how many bytes
        // must be left when it ends.
        let mut open: Vec<(Vec<Var>, usize, usize)> = Vec::new();
        loop {
            let len = self.count()?;
            let end = self.rest.len().checked_sub(len).ok_or(INVALID)?;
            let mut value = Var::void();
            if len > 0 {
                let kind = self.take(1)?[0];
                if kind != ARRAY {
                    value = self.scalar(kind, len - 1)?;
                    if self.rest.len() != end {
                        return Err(INVALID);
                    }
                } else if open.len() >= MAX_VALUE_DEPTH {
                    return Err(StateError::new(StateErrorKind::ValueTooDeep));
                } else {
                    let n = self.values(1)?;
                    open.push((reserved(n)?, n, end));
                    if n > 0 {
                        continue;
                    }
                    value = self.close(&mut open)?;
                }
            }
            // Hand the finished value to its array, closing every array it completes.
            loop {
                let Some((items, left, _)) = open.last_mut() else {
                    return Ok(value);
                };
                items.push(value);
                *left -= 1;
                if *left > 0 {
                    break;
                }
                value = self.close(&mut open)?;
            }
        }
    }

    fn close(&self, open: &mut Vec<(Vec<Var>, usize, usize)>) -> Result<Var, StateError> {
        match open.pop() {
            Some((items, _, end)) if self.rest.len() == end => Ok(Var::from(items)),
            _ => Err(INVALID),
        }
    }

    /// Reads a value other than an array, whose data is `len` bytes long.
    fn scalar(&mut self, kind: u8, len: usize) -> Result<Var, StateError> {
        Ok(match kind {
            TRUE => Var::from(true),
            FALSE => Var::from(false),
            UNDEFINED => Var::undefined(),
            INT => Var::from(i32::from_le_bytes(self.array()?)),
            INT64 => Var::from(i64::from_le_bytes(self.array()?)),
            DOUBLE => Var::from(f64::from_le_bytes(self.array()?)),
            STRING => Var::from(self.text()?),
            BINARY => {
                let bytes = self.take(len)?;
                let mut data = reserved(len)?;
                data.extend_from_slice(bytes);
                Var::from_bytes(data)
            }
            _ => return Err(INVALID),
        })
    }

    fn tree(&mut self, max_depth: usize) -> Result<Vec<Entry>, StateError> {
        let mut entries: Vec<Entry> = Vec::new();
        // The path to the current node, each with its number of children still to read.
        let mut path: Vec<(usize, usize)> = Vec::new();
        loop {
            if path.len() >= max_depth {
                return Err(LIMIT);
            }
            let ty = Identifier::new(self.name()?);
            let n = self.values(MIN_PROPERTY_LEN)?;
            let mut props: Vec<(Identifier, Var)> = reserved(n)?;
            let mut seen = HashSet::new();
            for _ in 0..n {
                let name = self.name()?;
                if !seen.insert(name) {
                    return Err(INVALID);
                }
                props.push((Identifier::new(name), self.value()?));
            }
            let children = self.items(MIN_NODE_LEN)?;
            self.nodes = self.nodes.checked_sub(children).ok_or(LIMIT)?;
            let index = entries.len();
            entries.push(Entry {
                ty,
                props,
                children,
                parent: path.last().map_or(0, |&(parent, _)| parent),
            });
            path.push((index, children));
            while path.last().is_some_and(|&(_, left)| left == 0) {
                path.pop();
            }
            match path.last_mut() {
                Some((_, left)) => *left -= 1,
                None => return Ok(entries),
            }
        }
    }
}

/// Reads what JUCE's `ValueTree::writeToStream` wrote into a new detached subtree.
///
/// Bytes after the tree are ignored, as JUCE ignores them (step `trailing` of
/// `read_trees.json`), because applications often store more data after a tree. The tree itself
/// must be exactly as JUCE writes one. This is stricter than JUCE, which reads a damaged tree as
/// far as it can and returns part of it. Nothing is added to the store until the whole tree has
/// been checked, and no log or undo records are made.
///
/// Names are interned as they are read, and interned names are never freed, so repeatedly
/// reading untrusted input grows the process's identifier table.
///
/// # Errors
/// `SYRP-STATE-0013` for corrupt or truncated input, `SYRP-STATE-0028` for the three zero bytes
/// that JUCE writes for an invalid `ValueTree`, `SYRP-STATE-0015` when `limits` are exceeded,
/// `SYRP-STATE-0016` for arrays nested deeper than [`MAX_VALUE_DEPTH`] and `SYRP-STATE-0017` when
/// memory for a value cannot be reserved.
///
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// use syrp_state::{Store, juce_compat::read_binary, persist::ReadLimits};
/// use syrp_var::{Identifier, Var};
/// let store = Store::new();
/// let saved = b"T\0\x01\x01p\0\x01\x05\x01\x01\0\0\0\0";
/// let root = read_binary(&store, mt, saved, ReadLimits::new()).unwrap();
/// assert_eq!(store.property(&root, Identifier::new("p")).unwrap(), Some(Var::from(1)));
/// # });
/// ```
#[doc(alias = "readFromData")]
pub fn read_binary(
    store: &Store,
    _mt: &MessageThread<'_>,
    bytes: &[u8],
    limits: ReadLimits,
) -> Result<NodeRef, StateError> {
    if bytes.len() > limits.max_bytes() {
        return Err(LIMIT);
    }
    if bytes.starts_with(&[0; 3]) {
        return Err(StateError::new(StateErrorKind::NoJuceTree));
    }
    let mut reader = Reader {
        rest: bytes,
        nodes: limits.max_nodes().checked_sub(1).ok_or(LIMIT)?, // The root.
        values: limits.max_values(),
    };
    Ok(install(store, reader.tree(limits.max_depth())?))
}

/// Reads [`write_binary`]'s layout from a zlib container, as JUCE's
/// `ValueTree::readFromGZIPData` does.
///
/// # Errors
/// As for [`read_binary`]. [`ReadLimits::max_bytes`] applies before and after unpacking, and a
/// damaged or cut-off container is `SYRP-STATE-0013`.
///
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// use syrp_state::{StateErrorKind, Store, juce_compat::read_binary_gzip, persist::ReadLimits};
/// let error = read_binary_gzip(&Store::new(), mt, b"T\0\0\0", ReadLimits::new()).unwrap_err();
/// assert_eq!(error.kind(), StateErrorKind::InvalidBinary);
/// # });
/// ```
#[doc(alias = "readFromGZIPData")]
pub fn read_binary_gzip(
    store: &Store,
    mt: &MessageThread<'_>,
    bytes: &[u8],
    limits: ReadLimits,
) -> Result<NodeRef, StateError> {
    if bytes.len() > limits.max_bytes() {
        return Err(LIMIT);
    }
    let plain = inflate(bytes, limits.max_bytes())?;
    read_binary(store, mt, &plain, limits)
}
