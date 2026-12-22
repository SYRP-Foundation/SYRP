//! The Syrp binary format: [`to_bytes`], [`from_bytes`] and their stream forms.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::rc::Rc;

use syrp_io::{InputStream, OutputStream};
use syrp_loop_api::MessageThread;
use syrp_var::{DynamicObject, Identifier, Var, VarView};

use crate::node::NodeKey;
use crate::persist::{Entry, install, ordered};
use crate::store::Inner;
use crate::{NodeRef, StateError, StateErrorKind, Store, StreamError};

const MAGIC: [u8; 8] = *b"SyrpTree";
const VERSION: u16 = 1;
/// Magic, version and payload length.
const HEADER_LEN: usize = 18;
/// The fewest bytes a node can take: a type index and two zero counts.
const MIN_NODE_LEN: usize = 3;

const VOID: u8 = 0;
const UNDEFINED: u8 = 1;
const FALSE: u8 = 2;
const TRUE: u8 = 3;
const INT: u8 = 4;
const INT64: u8 = 5;
const DOUBLE: u8 = 6;
const STRING: u8 = 7;
const ARRAY: u8 = 8;
const OBJECT: u8 = 9;
const BINARY: u8 = 10;

/// The deepest nesting of arrays and objects inside one property value that the binary
/// format holds. It is the same as [`json::MAX_DEPTH`](syrp_var::json::MAX_DEPTH).
///
/// The limit exists because dropping or comparing a [`Var`] recurses through its nesting.
/// Node depth is a separate matter, limited only by [`ReadLimits::max_depth`].
///
/// ```
/// assert_eq!(syrp_state::persist::MAX_VALUE_DEPTH, 100);
/// ```
pub const MAX_VALUE_DEPTH: usize = syrp_var::json::MAX_DEPTH;

/// What [`from_bytes`] and [`read_from`] accept before giving up with `SYRP-STATE-0015`.
///
/// Counts are checked when they are declared, before anything is allocated for them.
///
/// | Limit | Default |
/// |---|---|
/// | [`max_nodes`](Self::max_nodes) | 1,048,576 |
/// | [`max_depth`](Self::max_depth) | 262,144 |
/// | [`max_values`](Self::max_values) | 4,194,304 |
/// | [`max_bytes`](Self::max_bytes) | 268,435,456 (256 MiB) |
///
/// Writing has no limits, so a document larger than these defaults needs larger limits to
/// be read back.
///
/// ```
/// use syrp_state::persist::ReadLimits;
/// let limits = ReadLimits::new().with_max_nodes(100).with_max_bytes(4096);
/// assert_eq!(limits.max_nodes(), 100);
/// assert_eq!(limits.max_depth(), ReadLimits::default().max_depth());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadLimits {
    nodes: usize,
    depth: usize,
    values: usize,
    bytes: usize,
}

impl ReadLimits {
    /// The default limits.
    ///
    /// ```
    /// assert_eq!(syrp_state::persist::ReadLimits::new().max_nodes(), 1 << 20);
    /// ```
    #[must_use]
    pub const fn new() -> Self {
        Self {
            nodes: 1 << 20,
            depth: 1 << 18,
            values: 1 << 22,
            bytes: 1 << 28,
        }
    }

    /// Sets the most nodes a tree may have.
    ///
    /// ```
    /// let limits = syrp_state::persist::ReadLimits::new().with_max_nodes(9);
    /// assert_eq!(limits.max_nodes(), 9);
    /// ```
    #[must_use]
    pub const fn with_max_nodes(mut self, nodes: usize) -> Self {
        self.nodes = nodes;
        self
    }

    /// Sets the most levels of nodes a tree may have; the root alone is one level.
    ///
    /// ```
    /// let limits = syrp_state::persist::ReadLimits::new().with_max_depth(9);
    /// assert_eq!(limits.max_depth(), 9);
    /// ```
    #[must_use]
    pub const fn with_max_depth(mut self, depth: usize) -> Self {
        self.depth = depth;
        self
    }

    /// Sets the most values a tree may hold: every node property, array item and object
    /// property counts as one. This bounds memory, because a one-byte value on the wire
    /// takes many more bytes once decoded.
    ///
    /// ```
    /// let limits = syrp_state::persist::ReadLimits::new().with_max_values(9);
    /// assert_eq!(limits.max_values(), 9);
    /// ```
    #[must_use]
    pub const fn with_max_values(mut self, values: usize) -> Self {
        self.values = values;
        self
    }

    /// Sets the longest encoding accepted, in bytes, header included.
    ///
    /// ```
    /// let limits = syrp_state::persist::ReadLimits::new().with_max_bytes(9);
    /// assert_eq!(limits.max_bytes(), 9);
    /// ```
    #[must_use]
    pub const fn with_max_bytes(mut self, bytes: usize) -> Self {
        self.bytes = bytes;
        self
    }

    /// The most nodes a tree may have.
    ///
    /// ```
    /// assert_eq!(syrp_state::persist::ReadLimits::new().max_nodes(), 1_048_576);
    /// ```
    #[must_use]
    pub const fn max_nodes(self) -> usize {
        self.nodes
    }

    /// The most levels of nodes a tree may have.
    ///
    /// ```
    /// assert_eq!(syrp_state::persist::ReadLimits::new().max_depth(), 262_144);
    /// ```
    #[must_use]
    pub const fn max_depth(self) -> usize {
        self.depth
    }

    /// The most values a tree may hold.
    ///
    /// ```
    /// assert_eq!(syrp_state::persist::ReadLimits::new().max_values(), 4_194_304);
    /// ```
    #[must_use]
    pub const fn max_values(self) -> usize {
        self.values
    }

    /// The longest encoding accepted, in bytes.
    ///
    /// ```
    /// assert_eq!(syrp_state::persist::ReadLimits::new().max_bytes(), 268_435_456);
    /// ```
    #[must_use]
    pub const fn max_bytes(self) -> usize {
        self.bytes
    }
}

impl Default for ReadLimits {
    /// Same as [`ReadLimits::new`].
    fn default() -> Self {
        Self::new()
    }
}

const fn err(kind: StateErrorKind) -> StateError {
    StateError::new(kind)
}

const INVALID: StateError = err(StateErrorKind::InvalidBinary);
const LIMIT: StateError = err(StateErrorKind::ReadLimitExceeded);

/// Appends `n` in the shortest unsigned LEB128 form.
pub(crate) fn put_count(out: &mut Vec<u8>, mut n: usize) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

pub(crate) fn put_blob(out: &mut Vec<u8>, bytes: &[u8]) {
    put_count(out, bytes.len());
    out.extend_from_slice(bytes);
}

/// The tree part of an encoding, and the names it refers to by index.
#[derive(Default)]
struct Writer {
    body: Vec<u8>,
    names: Vec<Identifier>,
    index: HashMap<Identifier, usize>,
}

/// Work left to do inside one property value.
enum Step {
    Name(Identifier),
    Value(Var, usize),
}

impl Writer {
    fn name(&mut self, name: Identifier) {
        let next = self.names.len();
        let index = *self.index.entry(name).or_insert(next);
        if index == next {
            self.names.push(name);
        }
        put_count(&mut self.body, index);
    }

    fn value(&mut self, value: &Var) -> Result<(), StateError> {
        let mut steps = vec![Step::Value(value.clone(), 0)];
        while let Some(step) = steps.pop() {
            let (value, depth) = match step {
                Step::Name(name) => {
                    self.name(name);
                    continue;
                }
                Step::Value(value, depth) => (value, depth),
            };
            if depth >= MAX_VALUE_DEPTH && (value.is_array() || value.is_object()) {
                return Err(err(StateErrorKind::ValueTooDeep));
            }
            let out = &mut self.body;
            match value.as_view() {
                VarView::Undefined => out.push(UNDEFINED),
                VarView::Bool(b) => out.push(if b { TRUE } else { FALSE }),
                VarView::Int(n) => {
                    out.push(INT);
                    out.extend_from_slice(&n.to_le_bytes());
                }
                VarView::Int64(n) => {
                    out.push(INT64);
                    out.extend_from_slice(&n.to_le_bytes());
                }
                VarView::Double(x) => {
                    out.push(DOUBLE);
                    out.extend_from_slice(&x.to_le_bytes());
                }
                VarView::Str(text) => {
                    out.push(STRING);
                    put_blob(out, text.as_bytes());
                }
                VarView::Binary(bytes) => {
                    out.push(BINARY);
                    put_blob(out, bytes);
                }
                VarView::Array(items) => {
                    out.push(ARRAY);
                    put_count(out, items.len());
                    let items = items.iter().rev();
                    steps.extend(items.map(|item| Step::Value(item.clone(), depth + 1)));
                }
                VarView::Object(object) => {
                    let props = object.properties();
                    out.push(OBJECT);
                    put_count(out, props.len());
                    let start = steps.len();
                    for (name, item) in &props {
                        steps.push(Step::Name(name));
                        steps.push(Step::Value(item.clone(), depth + 1));
                    }
                    steps[start..].reverse();
                }
                VarView::Void => out.push(VOID),
                // `VarView` is non-exhaustive: never write a new variant as something else.
                _ => return Err(err(StateErrorKind::UnsupportedBinaryValue)),
            }
        }
        Ok(())
    }

    /// Appends the name table.
    fn put_names(&self, out: &mut Vec<u8>) {
        put_count(out, self.names.len());
        for name in &self.names {
            put_blob(out, name.as_str().as_bytes());
        }
    }

    fn finish(self) -> Vec<u8> {
        let mut table = Vec::new();
        self.put_names(&mut table);
        let payload = table.len() + self.body.len();
        let mut out = Vec::with_capacity(HEADER_LEN + payload);
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&(payload as u64).to_le_bytes());
        out.extend_from_slice(&table);
        out.extend_from_slice(&self.body);
        out
    }
}

/// Encodes a subtree in the [module's binary layout](crate::persist#binary-layout).
///
/// Every [`Var`] variant is kept exactly, down to the bits of an `f64`. An object is written
/// as its property list, in its own order: object identity is not kept, and an object
/// reached twice is written twice and read back as two objects.
///
/// # Errors
/// `SYRP-STATE-0003` for a node of another store, and `SYRP-STATE-0016` for a value nested
/// deeper than [`MAX_VALUE_DEPTH`], which includes an object that contains itself.
///
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// use syrp_state::{Store, persist::{ReadLimits, from_bytes, to_bytes}};
/// use syrp_var::{Identifier, Var};
/// let store = Store::new();
/// let root = store.create(mt, Identifier::new("Sample"));
/// store.set_property(mt, &root, Identifier::new("data"), Var::from_bytes([1, 2])).unwrap();
/// let bytes = to_bytes(&store, &root).unwrap();
/// let copy = from_bytes(&store, mt, &bytes, ReadLimits::new()).unwrap();
/// assert!(store.is_equivalent(&root, &copy).unwrap());
/// # });
/// ```
pub fn to_bytes(store: &Store, node: &NodeRef) -> Result<Vec<u8>, StateError> {
    let key = store.own(node)?;
    encode_tree(&store.rc().borrow(), key)
}

/// [`to_bytes`] inside an existing borrow of the store.
pub(crate) fn encode_tree(inner: &Inner, root: NodeKey) -> Result<Vec<u8>, StateError> {
    let mut stack = vec![root];
    let mut out = Writer::default();
    while let Some(key) = stack.pop() {
        let slot = inner.node(key);
        out.name(slot.node_type);
        put_count(&mut out.body, slot.props.len());
        for (name, value) in ordered(slot) {
            out.name(*name);
            out.value(value)?;
        }
        put_count(&mut out.body, slot.children.len());
        stack.extend(slot.children.iter().rev());
    }
    Ok(out.finish())
}

/// Appends one property as a name table, a name and a value.
pub(crate) fn put_property(
    out: &mut Vec<u8>,
    id: Identifier,
    value: &Var,
) -> Result<(), StateError> {
    let mut writer = Writer::default();
    writer.name(id);
    writer.value(value)?;
    writer.put_names(out);
    out.extend_from_slice(&writer.body);
    Ok(())
}

/// Checks a header and returns the payload length it declares.
fn read_header(header: &[u8], limits: ReadLimits) -> Result<usize, StateError> {
    let (magic, rest) = header.split_first_chunk::<8>().ok_or(INVALID)?;
    let (version, rest) = rest.split_first_chunk::<2>().ok_or(INVALID)?;
    let (payload, _) = rest.split_first_chunk::<8>().ok_or(INVALID)?;
    if *magic != MAGIC {
        return Err(INVALID);
    }
    if u16::from_le_bytes(*version) != VERSION {
        return Err(err(StateErrorKind::UnsupportedBinaryVersion));
    }
    match usize::try_from(u64::from_le_bytes(*payload)) {
        Ok(n) if n <= limits.bytes.saturating_sub(HEADER_LEN) => Ok(n),
        _ => Err(LIMIT),
    }
}

/// An array or object whose items are still being read.
enum Open {
    Array(Vec<Var>),
    Object(Rc<DynamicObject>, Identifier),
}

pub(crate) struct Reader<'a> {
    rest: &'a [u8],
    names: Vec<&'a str>,
    /// Interned names, a prefix of `names`: the writer numbers names in order of first use.
    ids: Vec<Identifier>,
    /// How many more nodes and values the limits allow.
    nodes: usize,
    values: usize,
}

impl<'a> Reader<'a> {
    fn new(payload: &'a [u8], limits: ReadLimits) -> Result<Self, StateError> {
        let mut reader = Self::bare(payload, limits)?;
        reader.read_names()?;
        Ok(reader)
    }

    /// A reader for bytes that do not begin with a name table.
    pub(crate) fn bare(bytes: &'a [u8], limits: ReadLimits) -> Result<Self, StateError> {
        Ok(Self {
            rest: bytes,
            names: Vec::new(),
            ids: Vec::new(),
            nodes: limits.nodes.checked_sub(1).ok_or(LIMIT)?, // The root.
            values: limits.values,
        })
    }

    fn read_names(&mut self) -> Result<(), StateError> {
        let mut seen = HashSet::new();
        for _ in 0..self.count(1)? {
            let name = self.text()?;
            if !seen.insert(name) {
                return Err(INVALID);
            }
            self.names.push(name);
        }
        Ok(())
    }

    /// Everything not yet read.
    pub(crate) fn rest(self) -> &'a [u8] {
        self.rest
    }

    /// Fails unless every byte and every name was used.
    pub(crate) fn finish(&self) -> Result<(), StateError> {
        if self.rest.is_empty() && self.ids.len() == self.names.len() {
            Ok(())
        } else {
            Err(INVALID)
        }
    }

    /// Reads what [`put_property`] wrote.
    pub(crate) fn property(&mut self) -> Result<(Identifier, Var), StateError> {
        self.read_names()?;
        self.values = self.values.checked_sub(1).ok_or(LIMIT)?;
        Ok((self.name()?, self.value()?))
    }

    /// Reads a UTF-8 blob.
    pub(crate) fn text(&mut self) -> Result<&'a str, StateError> {
        std::str::from_utf8(self.slice()?).map_err(|_| INVALID)
    }

    /// Reads a count and then that many numbers.
    pub(crate) fn numbers(&mut self) -> Result<Vec<usize>, StateError> {
        let n = self.count(1)?;
        let mut out = reserved(n)?;
        for _ in 0..n {
            out.push(self.number()?);
        }
        Ok(out)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], StateError> {
        let (head, rest) = self.rest.split_at_checked(n).ok_or(INVALID)?;
        self.rest = rest;
        Ok(head)
    }

    pub(crate) fn array<const N: usize>(&mut self) -> Result<[u8; N], StateError> {
        let (head, rest) = self.rest.split_first_chunk().ok_or(INVALID)?;
        self.rest = rest;
        Ok(*head)
    }

    /// Reads a LEB128 number, accepting only the shortest form.
    pub(crate) fn number(&mut self) -> Result<usize, StateError> {
        let mut n = 0u64;
        for shift in (0..64).step_by(7) {
            let [byte] = self.array()?;
            let bits = u64::from(byte & 0x7F);
            if (bits << shift) >> shift != bits || (byte == 0 && shift > 0) {
                return Err(INVALID);
            }
            n |= bits << shift;
            if byte & 0x80 == 0 {
                return usize::try_from(n).map_err(|_| INVALID);
            }
        }
        Err(INVALID)
    }

    /// Reads the number of items that follow, each at least `min_len` bytes long.
    fn count(&mut self, min_len: usize) -> Result<usize, StateError> {
        let n = self.number()?;
        if n > self.rest.len() / min_len {
            return Err(INVALID);
        }
        Ok(n)
    }

    pub(crate) fn value_count(&mut self, min_len: usize) -> Result<usize, StateError> {
        let n = self.count(min_len)?;
        self.values = self.values.checked_sub(n).ok_or(LIMIT)?;
        Ok(n)
    }

    fn slice(&mut self) -> Result<&'a [u8], StateError> {
        let n = self.number()?;
        self.take(n)
    }

    fn blob(&mut self) -> Result<Vec<u8>, StateError> {
        let bytes = self.slice()?;
        let mut out = reserved(bytes.len())?;
        out.extend_from_slice(bytes);
        Ok(out)
    }

    fn name(&mut self) -> Result<Identifier, StateError> {
        let index = self.number()?;
        if index == self.ids.len() {
            let name = self.names.get(index).ok_or(INVALID)?;
            self.ids.push(Identifier::new(name));
        }
        self.ids.get(index).copied().ok_or(INVALID)
    }

    fn value(&mut self) -> Result<Var, StateError> {
        // Each open container with the number of its items still to finish.
        let mut open: Vec<(Open, usize)> = Vec::new();
        loop {
            let [tag] = self.array()?;
            if matches!(tag, ARRAY | OBJECT) && open.len() >= MAX_VALUE_DEPTH {
                return Err(INVALID);
            }
            let mut value = match tag {
                VOID => Var::void(),
                UNDEFINED => Var::undefined(),
                FALSE => Var::from(false),
                TRUE => Var::from(true),
                INT => Var::from(i32::from_le_bytes(self.array()?)),
                INT64 => Var::from(i64::from_le_bytes(self.array()?)),
                DOUBLE => Var::from(f64::from_le_bytes(self.array()?)),
                STRING => Var::from(String::from_utf8(self.blob()?).map_err(|_| INVALID)?),
                BINARY => Var::from_bytes(self.blob()?),
                ARRAY => {
                    let n = self.value_count(1)?;
                    let items = reserved(n)?;
                    if n > 0 {
                        open.push((Open::Array(items), n));
                        continue;
                    }
                    Var::from(items)
                }
                OBJECT => {
                    let n = self.value_count(2)?;
                    if n > 0 {
                        let name = self.name()?;
                        open.push((Open::Object(Rc::new(DynamicObject::new()), name), n));
                        continue;
                    }
                    Var::new_object()
                }
                _ => return Err(INVALID),
            };
            // Hand the finished value to its container, closing every container it completes.
            loop {
                let Some((container, left)) = open.last_mut() else {
                    return Ok(value);
                };
                *left -= 1;
                match container {
                    Open::Array(items) => items.push(value),
                    Open::Object(object, name) => {
                        let before = object.property_count();
                        object.set_property(*name, value);
                        if object.property_count() == before {
                            return Err(INVALID); // A repeated name.
                        }
                        if *left > 0 {
                            *name = self.name()?;
                        }
                    }
                }
                if *left > 0 {
                    break;
                }
                value = match open.pop() {
                    Some((Open::Array(items), _)) => Var::from(items),
                    Some((Open::Object(object, _), _)) => Var::from(object),
                    None => return Err(INVALID),
                };
            }
        }
    }

    fn tree(mut self, max_depth: usize) -> Result<Vec<Entry>, StateError> {
        let mut entries: Vec<Entry> = Vec::new();
        // The path to the current node, each with its number of children still to read.
        let mut path: Vec<(usize, usize)> = Vec::new();
        loop {
            if path.len() >= max_depth {
                return Err(LIMIT);
            }
            let ty = self.name()?;
            let n = self.value_count(2)?;
            let mut props: Vec<(Identifier, Var)> = reserved(n)?;
            for _ in 0..n {
                let name = self.name()?;
                if props
                    .last()
                    .is_some_and(|(last, _)| last.cmp_text(name).is_ge())
                {
                    return Err(INVALID);
                }
                props.push((name, self.value()?));
            }
            let children = self.count(MIN_NODE_LEN)?;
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
                None => break,
            }
        }
        self.finish()?;
        Ok(entries)
    }
}

pub(crate) fn reserved<T>(n: usize) -> Result<Vec<T>, StateError> {
    let mut out = Vec::new();
    out.try_reserve_exact(n)
        .map_err(|_| err(StateErrorKind::OutOfMemory))?;
    Ok(out)
}

fn read_payload(payload: &[u8], limits: ReadLimits) -> Result<Vec<Entry>, StateError> {
    Reader::new(payload, limits)?.tree(limits.depth)
}

/// Checks and decodes a whole [`to_bytes`] encoding without touching a store.
pub(crate) fn decode_tree(bytes: &[u8], limits: ReadLimits) -> Result<Vec<Entry>, StateError> {
    let (header, payload) = bytes.split_at_checked(HEADER_LEN).ok_or(INVALID)?;
    if read_header(header, limits)? != payload.len() {
        return Err(INVALID);
    }
    read_payload(payload, limits)
}

/// Decodes [`to_bytes`] output into a new detached subtree.
///
/// Only the exact bytes [`to_bytes`] writes are accepted: trailing bytes, overlong numbers,
/// unused or repeated names and properties out of order are all errors. Nothing is added to
/// the store until the whole input has been checked, and no log or undo records are made.
///
/// Names are interned as they are read, and interned names are never freed, so repeatedly
/// reading untrusted input grows the process's identifier table. [`DynamicObject`] looks names
/// up by linear search, so one object with very many properties is slow to read: lower
/// [`ReadLimits::max_values`] for untrusted input.
///
/// # Errors
/// `SYRP-STATE-0013` for corrupt or truncated input, `SYRP-STATE-0014` for an unknown format
/// version, `SYRP-STATE-0015` when `limits` are exceeded and `SYRP-STATE-0017` when memory
/// for a value cannot be reserved.
///
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// use syrp_state::{StateErrorKind, Store, persist::{ReadLimits, from_bytes}};
/// let error = from_bytes(&Store::new(), mt, b"not a tree", ReadLimits::new()).unwrap_err();
/// assert_eq!(error.kind(), StateErrorKind::InvalidBinary);
/// # });
/// ```
pub fn from_bytes(
    store: &Store,
    _mt: &MessageThread<'_>,
    bytes: &[u8],
    limits: ReadLimits,
) -> Result<NodeRef, StateError> {
    Ok(install(store, decode_tree(bytes, limits)?))
}

/// Writes [`to_bytes`] output to a stream, at its current position. The stream is neither
/// flushed nor compressed; wrap it in a gzip stream to compress.
///
/// # Errors
/// [`StreamError::State`] as for [`to_bytes`], in which case nothing was written, or
/// [`StreamError::Io`] from the stream, which may then hold part of the encoding.
///
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// use syrp_state::{Store, persist::{to_bytes, write_to}};
/// let store = Store::new();
/// let root = store.create(mt, syrp_var::Identifier::new("Root"));
/// let mut out = syrp_io::MemoryOutputStream::new();
/// write_to(&store, &root, &mut out).unwrap();
/// assert_eq!(out.data(), to_bytes(&store, &root).unwrap());
/// # });
/// ```
pub fn write_to(
    store: &Store,
    node: &NodeRef,
    output: &mut dyn OutputStream,
) -> Result<(), StreamError> {
    let bytes = to_bytes(store, node)?;
    output.write_all(&bytes).map_err(syrp_io::IoError::from)?;
    Ok(())
}

/// Reads exactly `n` bytes. The buffer grows with the data that arrives, so a forged length
/// alone allocates nothing.
fn read_exactly(input: &mut dyn InputStream, n: usize) -> Result<Vec<u8>, StreamError> {
    let mut bytes = Vec::new();
    Read::take(input, n as u64)
        .read_to_end(&mut bytes)
        .map_err(syrp_io::IoError::from)?;
    if bytes.len() == n {
        Ok(bytes)
    } else {
        Err(INVALID.into())
    }
}

/// Reads one [`write_to`] encoding from a stream into a new detached subtree, as
/// [`from_bytes`] does. On success the stream is left just after the encoding, so several
/// trees can follow each other in one stream; after an error its position is unspecified.
///
/// Attach the result with [`Store::add_child`], or
/// [`Store::add_child_with_undo`](crate::Store::add_child_with_undo) to make that undoable.
///
/// # Errors
/// [`StreamError::State`] as for [`from_bytes`] (a stream that ends early is
/// `SYRP-STATE-0013`), or [`StreamError::Io`] when the stream itself fails.
///
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// use syrp_state::{Store, persist::{ReadLimits, read_from, to_bytes}};
/// let store = Store::new();
/// let root = store.create(mt, syrp_var::Identifier::new("Root"));
/// let mut input = syrp_io::MemoryInputStream::from_vec(to_bytes(&store, &root).unwrap());
/// let copy = read_from(&store, mt, &mut input, ReadLimits::new()).unwrap();
/// assert!(store.is_equivalent(&root, &copy).unwrap());
/// # });
/// ```
pub fn read_from(
    store: &Store,
    _mt: &MessageThread<'_>,
    input: &mut dyn InputStream,
    limits: ReadLimits,
) -> Result<NodeRef, StreamError> {
    let header = read_exactly(input, HEADER_LEN)?;
    let payload = read_exactly(input, read_header(&header, limits)?)?;
    Ok(install(store, read_payload(&payload, limits)?))
}
