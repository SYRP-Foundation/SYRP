//! Keeping a copy of a subtree in step: [`Synchroniser`] and its message format.
//!
//! A [`Synchroniser`] turns every change under a root node into one byte message and hands it
//! to a sink. The caller carries the messages, in order, to wherever the copy lives, for
//! example another process, where [`apply_change`] makes the same changes.
//!
//! # Message layout
//! The layout, version 1, is Syrp's own; it is not the format of JUCE's
//! `ValueTreeSynchroniser`. It uses the terms of the
//! [persistence binary layout](crate::persist#binary-layout): a *count* is a shortest-form
//! LEB128 number, a *blob* is a count and that many bytes, and fixed-width numbers are
//! little-endian.
//!
//! | Part | Contents |
//! |---|---|
//! | magic | the 4 bytes `SyrM` |
//! | version | `u16`, 1 |
//! | kind | 1 byte |
//! | the rest | depends on the kind |
//!
//! | Kind | Change | The rest |
//! |---|---|---|
//! | 1 | full sync | the root's subtree as a *tree* |
//! | 2 | property set | *path* of the node, then a *property* |
//! | 3 | property removed | *path* of the node, then the property's name as a UTF-8 blob |
//! | 4 | child added | *path* of the parent, a count (the child's index), then its subtree as a *tree* |
//! | 5 | child removed | *path* of the parent, then a count (the index the child had) |
//! | 6 | child moved | *path* of the parent, then two counts (the old index and the new one) |
//!
//! - A *path* is a count of steps, then one count per step: the child index to follow, starting
//!   from the root. The root's own path has no steps.
//! - A *tree* is exactly what [`persist::to_bytes`](crate::persist::to_bytes) writes, up to the
//!   end of the message.
//! - A *property* is a name table, a name and a value, each as in the persistence layout.
//!
//! An added child's index is its place after the insertion, and a removed child's is its place
//! before the removal. A moved child's old index is its place before the move and its new index
//! its place after it.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::fmt;
use std::rc::Rc;

use syrp_loop_api::MessageThread;
use syrp_var::{Identifier, Var};

use crate::binary::{
    ReadLimits, Reader, decode_tree, encode_tree, put_blob, put_count, put_property,
};
use crate::log::Change;
use crate::node::{NodeKey, NodeRef};
use crate::persist::{Entry, install};
use crate::store::{Inner, Store};
use crate::{StateError, StateErrorKind, UndoManager};

const MAGIC: [u8; 4] = *b"SyrM";
const VERSION: u16 = 1;

const FULL_SYNC: u8 = 1;
const PROPERTY_SET: u8 = 2;
const PROPERTY_REMOVED: u8 = 3;
const CHILD_ADDED: u8 = 4;
const CHILD_REMOVED: u8 = 5;
const CHILD_MOVED: u8 = 6;

/// The synchronisers an applied change is kept from.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Mute {
    /// Every synchroniser of this root.
    Root(NodeKey),
    /// The synchroniser with this id.
    One(u64),
}

/// The callback messages go to, shared so it can run without a borrow of the store.
type Sink = Rc<RefCell<dyn FnMut(&MessageThread<'_>, &[u8])>>;

/// One registered [`Synchroniser`].
pub(crate) struct SyncSlot {
    id: u64,
    root: NodeKey,
    sink: Sink,
    /// Messages not yet sent, oldest first. Each may go once `Inner::delivered` reaches the
    /// number beside it, which is when its change is being delivered to listeners.
    pending: VecDeque<(u64, Vec<u8>)>,
    /// Why messages stopped, until the next full sync.
    error: Option<StateError>,
}

/// Sends every change under a root node to a sink, as one [message](self#message-layout) each.
///
/// The sink runs on the message thread while the change is delivered, after the store's
/// listeners have heard it, and gets the messages in the order of the change log. Every
/// message describes the tree as it was at its own change, even if listeners have changed it
/// again since. Changes outside the root's subtree, and to the root's own parent, send nothing.
///
/// A copy starts from [`send_full_sync`](Self::send_full_sync); making a synchroniser sends
/// nothing by itself. The sink may change the store: those changes send their messages after
/// the current one. The synchroniser keeps its root alive, and dropping it unsubscribes.
///
/// Changes made inside a [`DynamicObject`](syrp_var::DynamicObject) held by a property are not
/// store changes, so they are not sent until the property is set or a full sync is made.
///
/// # Changes that cannot be encoded
/// A property value that nests deeper than
/// [`MAX_VALUE_DEPTH`](crate::persist::MAX_VALUE_DEPTH) has no encoding. The change itself still
/// succeeds, but it cannot be sent, and later messages could then name the wrong nodes. So the
/// synchroniser stops, [`error`](Self::error) says why, and a successful
/// [`send_full_sync`](Self::send_full_sync) starts it again.
///
/// ```
/// use std::{cell::RefCell, rc::Rc};
/// use syrp_state::{Store, sync::Synchroniser};
/// use syrp_var::Identifier;
///
/// syrp_loop_api::ManualLoop::new().with_token(|mt| {
///     let store = Store::new();
///     let root = store.create(mt, Identifier::new("Synth"));
///     let sent: Rc<RefCell<Vec<Vec<u8>>>> = Rc::default();
///     let out = Rc::clone(&sent);
///     let sync = Synchroniser::new(&store, mt, root.clone(), move |_, message| {
///         out.borrow_mut().push(message.to_vec());
///     })
///     .unwrap();
///     sync.send_full_sync(mt).unwrap();
///     store.set_property(mt, &root, Identifier::new("gain"), 0.5).unwrap();
///     assert_eq!(sent.borrow().len(), 2);
/// });
/// ```
#[doc(alias = "ValueTreeSynchroniser")]
#[must_use = "dropping a Synchroniser stops its messages"]
pub struct Synchroniser {
    root: NodeRef,
    id: u64,
}

impl Synchroniser {
    /// Starts sending the changes under `root` to `sink`.
    ///
    /// # Errors
    /// `SYRP-STATE-0003` if `root` belongs to another store.
    ///
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// use syrp_state::{Store, sync::Synchroniser};
    /// let root = Store::new().create(mt, syrp_var::Identifier::new("Root"));
    /// assert!(Synchroniser::new(&Store::new(), mt, root, |_, _| {}).is_err()); // another store
    /// # });
    /// ```
    pub fn new(
        store: &Store,
        _mt: &MessageThread<'_>,
        root: NodeRef,
        sink: impl FnMut(&MessageThread<'_>, &[u8]) + 'static,
    ) -> Result<Self, StateError> {
        let key = store.own(&root)?;
        let mut inner = store.rc().borrow_mut();
        let id = inner.next_sync;
        inner.next_sync += 1;
        inner.syncs.push(SyncSlot {
            id,
            root: key,
            sink: Rc::new(RefCell::new(sink)),
            pending: VecDeque::new(),
            error: None,
        });
        Ok(Self { root, id })
    }

    /// The node whose subtree is sent.
    ///
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// use syrp_state::{Store, sync::Synchroniser};
    /// let store = Store::new();
    /// let root = store.create(mt, syrp_var::Identifier::new("Root"));
    /// let sync = Synchroniser::new(&store, mt, root.clone(), |_, _| {}).unwrap();
    /// assert_eq!(sync.root(), &root);
    /// # });
    /// ```
    #[doc(alias = "getRoot")]
    #[must_use]
    pub fn root(&self) -> &NodeRef {
        &self.root
    }

    /// Sends one message holding the whole subtree as it is now, which a copy can start from.
    ///
    /// Called from a listener, it replaces the messages of changes still being delivered, since
    /// the subtree already includes them. Called from this synchroniser's own sink, the message
    /// is sent once that call of the sink returns.
    ///
    /// # Errors
    /// `SYRP-STATE-0016` if a property value nests too deeply. Nothing is sent then.
    ///
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// use std::{cell::Cell, rc::Rc};
    /// use syrp_state::{Store, sync::Synchroniser};
    /// let store = Store::new();
    /// let root = store.create(mt, syrp_var::Identifier::new("Root"));
    /// let length = Rc::new(Cell::new(0));
    /// let l = Rc::clone(&length);
    /// let sync = Synchroniser::new(&store, mt, root, move |_, m| l.set(m.len())).unwrap();
    /// sync.send_full_sync(mt).unwrap();
    /// assert!(length.get() > 0);
    /// # });
    /// ```
    #[doc(alias = "sendFullSyncCallback")]
    pub fn send_full_sync(&self, mt: &MessageThread<'_>) -> Result<(), StateError> {
        let store = Store::from_rc(&self.root.store);
        {
            let mut inner = store.rc().borrow_mut();
            let mut message = header(FULL_SYNC);
            message.extend(encode_tree(&inner, self.root.key)?);
            let due = inner.delivered;
            if let Some(slot) = inner.sync_slot(self.id) {
                slot.error = None;
                slot.pending.clear();
                slot.pending.push_back((due, message));
            }
        }
        store.send_pending(mt, self.id);
        Ok(())
    }

    /// Applies a message from this synchroniser's peer to its root, as [`apply_change`] does.
    ///
    /// Only this synchroniser stays silent about the change. Others with the same root do send
    /// it, so a node with one synchroniser per peer passes each peer's changes on to the rest.
    ///
    /// # Errors
    /// As for [`apply_change`].
    ///
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// use std::rc::Rc;
    /// use syrp_state::{Store, sync::Synchroniser};
    /// use syrp_var::Identifier;
    /// let store = Store::new();
    /// let [a, b] = [(); 2].map(|()| store.create(mt, Identifier::new("Root")));
    /// let copy = Rc::new(Synchroniser::new(&store, mt, b.clone(), |_, _| {}).unwrap());
    /// let to = Rc::clone(&copy);
    /// let _sync = Synchroniser::new(&store, mt, a.clone(), move |mt, message| {
    ///     to.apply_change(mt, message, None).unwrap();
    /// })
    /// .unwrap();
    /// store.set_property(mt, &a, Identifier::new("x"), 1).unwrap();
    /// assert!(store.is_equivalent(&a, &b).unwrap());
    /// # });
    /// ```
    pub fn apply_change(
        &self,
        mt: &MessageThread<'_>,
        message: &[u8],
        undo: Option<&mut UndoManager>,
    ) -> Result<(), StateError> {
        let store = Store::from_rc(&self.root.store);
        apply(&store, mt, &self.root, message, undo, Mute::One(self.id))
    }

    /// Why the synchroniser stopped sending changes, or `None` while it is working. See
    /// [Changes that cannot be encoded](Self#changes-that-cannot-be-encoded).
    ///
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// use syrp_state::{StateErrorKind, Store, persist::MAX_VALUE_DEPTH, sync::Synchroniser};
    /// use syrp_var::{Identifier, Var};
    /// let store = Store::new();
    /// let root = store.create(mt, Identifier::new("Root"));
    /// let sync = Synchroniser::new(&store, mt, root.clone(), |_, _| {}).unwrap();
    /// let deep = (0..=MAX_VALUE_DEPTH).fold(Var::void(), |inner, _| Var::from(vec![inner]));
    /// store.set_property(mt, &root, Identifier::new("x"), deep).unwrap();
    /// assert_eq!(sync.error().unwrap().kind(), StateErrorKind::ValueTooDeep);
    /// store.remove_property(mt, &root, Identifier::new("x")).unwrap();
    /// sync.send_full_sync(mt).unwrap();
    /// assert!(sync.error().is_none());
    /// # });
    /// ```
    #[must_use]
    pub fn error(&self) -> Option<StateError> {
        self.root.store.borrow_mut().sync_slot(self.id)?.error
    }
}

impl Drop for Synchroniser {
    fn drop(&mut self) {
        let removed = {
            let mut inner = self.root.store.borrow_mut();
            let at = inner.syncs.iter().position(|s| s.id == self.id);
            at.map(|at| inner.syncs.remove(at))
        };
        drop(removed); // outside the borrow: the sink may own handles
    }
}

impl fmt::Debug for Synchroniser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Synchroniser").field(&self.root.key).finish()
    }
}

fn header(kind: u8) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.push(kind);
    out
}

impl Store {
    /// Sends the messages of the record being delivered, one synchroniser after another.
    pub(crate) fn send_due(&self, mt: &MessageThread<'_>) {
        let mut next = 0;
        loop {
            let id = {
                let inner = self.rc().borrow();
                let mut later = inner.syncs.iter().filter(|s| s.id >= next);
                let due = later.find(|s| s.next_due(inner.delivered));
                let Some(slot) = due else { return };
                slot.id
            };
            self.send_pending(mt, id);
            next = id + 1;
        }
    }

    /// Sends what is due from synchroniser `id`. If its sink is already running, further up the
    /// stack, that call's loop sends the rest when the sink returns.
    fn send_pending(&self, mt: &MessageThread<'_>, id: u64) {
        let sink = match self.rc().borrow_mut().sync_slot(id) {
            Some(slot) => Rc::clone(&slot.sink),
            None => return,
        };
        let Ok(mut sink) = sink.try_borrow_mut() else {
            return;
        };
        loop {
            let message = {
                let mut inner = self.rc().borrow_mut();
                let delivered = inner.delivered;
                // The sink may have dropped its own synchroniser.
                let slot = inner.sync_slot(id).filter(|s| s.next_due(delivered));
                slot.and_then(|s| s.pending.pop_front())
            };
            let Some((_, message)) = message else { return };
            sink(mt, &message);
        }
    }
}

impl SyncSlot {
    fn next_due(&self, delivered: u64) -> bool {
        self.pending
            .front()
            .is_some_and(|&(due, _)| due <= delivered)
    }
}

impl Inner {
    fn sync_slot(&mut self, id: u64) -> Option<&mut SyncSlot> {
        self.syncs.iter_mut().find(|s| s.id == id)
    }

    /// Queues `change`, which was just made and is about to be logged, for every synchroniser
    /// it is under.
    pub(crate) fn queue_messages(&mut self, change: &Change) {
        let mut syncs = std::mem::take(&mut self.syncs);
        let muted = |s: &SyncSlot| match self.mute {
            Some(Mute::Root(root)) => s.root == root,
            Some(Mute::One(id)) => s.id == id,
            None => false,
        };
        for slot in syncs.iter_mut().filter(|s| s.error.is_none() && !muted(s)) {
            match self.message(slot.root, change) {
                Ok(Some(message)) => slot.pending.push_back((self.next_seq + 1, message)),
                Ok(None) => {}
                Err(error) => slot.error = Some(error),
            }
        }
        self.syncs = syncs;
    }

    /// The message for `change`, or `None` if it is not under `root`.
    fn message(&self, root: NodeKey, change: &Change) -> Result<Option<Vec<u8>>, StateError> {
        let kind = match change {
            Change::PropertyChanged { .. } => PROPERTY_SET,
            Change::PropertyRemoved { .. } => PROPERTY_REMOVED,
            Change::ChildAdded { .. } => CHILD_ADDED,
            Change::ChildRemoved { .. } => CHILD_REMOVED,
            Change::ChildMoved { .. } => CHILD_MOVED,
            // The child records say it all.
            Change::ParentChanged { .. } => return Ok(None),
        };
        let Some(path) = self.path(root, change.node()) else {
            return Ok(None);
        };
        let mut out = header(kind);
        put_count(&mut out, path.len());
        for &index in path.iter().rev() {
            put_count(&mut out, index);
        }
        match change {
            Change::PropertyChanged { id, new, .. } => put_property(&mut out, *id, new)?,
            Change::PropertyRemoved { id, .. } => put_blob(&mut out, id.as_str().as_bytes()),
            Change::ChildAdded { child, index, .. } => {
                put_count(&mut out, *index);
                out.extend(encode_tree(self, *child)?);
            }
            Change::ChildRemoved { index, .. } => put_count(&mut out, *index),
            Change::ChildMoved { from, to, .. } => {
                put_count(&mut out, *from);
                put_count(&mut out, *to);
            }
            Change::ParentChanged { .. } => {}
        }
        Ok(Some(out))
    }

    /// The child indices from `node` up to `root` (last step first), or `None` if `node` is not
    /// in `root`'s subtree. Indices are looked up only once the node is known to be under it.
    fn path(&self, root: NodeKey, node: NodeKey) -> Option<Vec<usize>> {
        if !self.is_self_or_ancestor(root, node) {
            return None;
        }
        let mut path = Vec::new();
        let mut at = node;
        while at != root {
            let parent = self.node(at).parent?;
            path.push(self.node(parent).children.iter().position(|c| *c == at)?);
            at = parent;
        }
        Some(path)
    }
}

/// Applies one [message](self#message-layout) from a [`Synchroniser`] to the copy whose root is
/// `target_root`.
///
/// Start the copy with a full sync, then apply every message once, in order. A full sync
/// replaces the properties and children of `target_root` and keeps the node itself, with its
/// handles, listeners and place in its own tree. Listeners hear the changes as usual. With
/// `undo`, the change is recorded in the manager's current transaction.
///
/// Synchronisers whose root is `target_root` do not send the change, so two copies can each
/// send to the other without an echo. Changes that listeners make in response are sent. To send
/// a change on to further copies, use [`Synchroniser::apply_change`]. Two sides that change
/// the same tree at once can still fall out of step: resolving that is up to the caller.
///
/// The message is checked completely before anything changes, against the default
/// [`ReadLimits`]. Its names are interned as they are read and never freed, as for
/// [`persist::from_bytes`](crate::persist::from_bytes). Removing a property the node does not
/// have does nothing.
///
/// # Errors
/// The copy is unchanged after any error:
/// - `SYRP-STATE-0003` if `target_root` belongs to another store, and `SYRP-STATE-0007` if
///   `undo` does.
/// - `SYRP-STATE-0015` and `SYRP-STATE-0017` if the message exceeds the limits or the memory
///   available.
/// - `SYRP-STATE-0019` if the message is corrupt or cut short.
/// - `SYRP-STATE-0020` if its version, or the kind of change, is unknown.
/// - `SYRP-STATE-0021` if it names a node or child index the copy does not have.
/// - `SYRP-STATE-0022` if it is a full sync for a root of another type.
///
/// ```
/// use std::rc::Rc;
/// use syrp_state::{Store, sync::{Synchroniser, apply_change}};
/// use syrp_var::{Identifier, Var};
///
/// syrp_loop_api::ManualLoop::new().with_token(|mt| {
///     let (source, name, gain) = (Store::new(), Identifier::new("Synth"), Identifier::new("gain"));
///     let root = source.create(mt, name);
///     source.set_property(mt, &root, gain, 0.5).unwrap();
///
///     let editor = Rc::new(Store::new()); // stands in for another process
///     let copy = editor.create(mt, name);
///     let (to, target) = (Rc::clone(&editor), copy.clone());
///     let sync = Synchroniser::new(&source, mt, root.clone(), move |mt, message| {
///         apply_change(&to, mt, &target, message, None).unwrap();
///     })
///     .unwrap();
///     sync.send_full_sync(mt).unwrap();
///     assert_eq!(editor.property(&copy, gain).unwrap(), Some(Var::from(0.5)));
///     source.set_property(mt, &root, gain, 0.75).unwrap();
///     assert_eq!(editor.property(&copy, gain).unwrap(), Some(Var::from(0.75)));
/// });
/// ```
#[doc(alias = "applyChange")]
pub fn apply_change(
    store: &Store,
    mt: &MessageThread<'_>,
    target_root: &NodeRef,
    message: &[u8],
    undo: Option<&mut UndoManager>,
) -> Result<(), StateError> {
    let mute = Mute::Root(target_root.key);
    apply(store, mt, target_root, message, undo, mute)
}

/// A decoded message.
enum Message {
    Full(Vec<Entry>),
    /// A change to the node at this path.
    At(Vec<usize>, Edit),
}

enum Edit {
    Set(Identifier, Var),
    Remove(Identifier),
    Add(usize, Vec<Entry>),
    RemoveChild(usize),
    Move(usize, usize),
}

const INVALID: StateError = StateError::new(StateErrorKind::InvalidMessage);
const UNSUPPORTED: StateError = StateError::new(StateErrorKind::UnsupportedMessage);
const NOT_FOUND: StateError = StateError::new(StateErrorKind::MessagePathNotFound);

fn decode(bytes: &[u8]) -> Result<Message, StateError> {
    let limits = ReadLimits::new();
    if bytes.len() > limits.max_bytes() {
        return Err(StateError::new(StateErrorKind::ReadLimitExceeded));
    }
    let mut reader = Reader::bare(bytes, limits)?;
    if reader.array()? != MAGIC {
        return Err(INVALID);
    }
    if u16::from_le_bytes(reader.array()?) != VERSION {
        return Err(UNSUPPORTED);
    }
    let [kind] = reader.array()?;
    if kind == FULL_SYNC {
        return Ok(Message::Full(decode_tree(reader.rest(), limits)?));
    }
    if !(PROPERTY_SET..=CHILD_MOVED).contains(&kind) {
        return Err(UNSUPPORTED);
    }
    let path = reader.numbers()?;
    let edit = match kind {
        PROPERTY_SET => {
            let (id, value) = reader.property()?;
            Edit::Set(id, value)
        }
        PROPERTY_REMOVED => {
            let name = reader.text()?;
            reader.finish()?; // before the name is interned
            Edit::Remove(Identifier::new(name))
        }
        CHILD_ADDED => {
            let index = reader.number()?;
            let tree = decode_tree(reader.rest(), limits)?;
            return Ok(Message::At(path, Edit::Add(index, tree)));
        }
        CHILD_REMOVED => Edit::RemoveChild(reader.number()?),
        _ => {
            let (from, to) = (reader.number()?, reader.number()?);
            if from == to {
                return Err(INVALID); // Such a move is never logged.
            }
            Edit::Move(from, to)
        }
    };
    reader.finish()?;
    Ok(Message::At(path, edit))
}

/// [`decode`], with the codes of the binary format turned into those of messages.
fn read_message(bytes: &[u8]) -> Result<Message, StateError> {
    decode(bytes).map_err(|error| match error.kind() {
        StateErrorKind::InvalidBinary => INVALID,
        StateErrorKind::UnsupportedBinaryVersion => UNSUPPORTED,
        _ => error,
    })
}

fn apply(
    store: &Store,
    mt: &MessageThread<'_>,
    target_root: &NodeRef,
    message: &[u8],
    undo: Option<&mut UndoManager>,
    mute: Mute,
) -> Result<(), StateError> {
    let root = store.own(target_root)?;
    let message = read_message(message)?;
    // Everything the message names is checked here, before the first change.
    let node = {
        let inner = store.rc().borrow();
        match &message {
            Message::Full(entries) => {
                if entries[0].ty != inner.node(root).node_type {
                    return Err(StateError::new(StateErrorKind::RootTypeMismatch));
                }
                root
            }
            Message::At(path, edit) => {
                let mut at = root;
                for &index in path {
                    at = *inner.node(at).children.get(index).ok_or(NOT_FOUND)?;
                }
                let len = inner.node(at).children.len();
                let fits = match edit {
                    Edit::Set(..) | Edit::Remove(_) => true,
                    Edit::Add(index, _) => *index <= len,
                    Edit::RemoveChild(index) => *index < len,
                    Edit::Move(from, to) => *from < len && *to < len,
                };
                if !fits {
                    return Err(NOT_FOUND);
                }
                at
            }
        }
    };
    let node = store.upgrade(node)?;
    let change = || {
        // Trees are built before the mute is set, so that it covers only this mutation. The
        // mutation's `flush` clears it before any listener runs.
        let mute = || store.rc().borrow_mut().mute = Some(mute);
        match message {
            Message::Full(entries) => {
                let from = install(store, entries);
                mute();
                store.replace_contents(mt, node.key, &from);
                Ok(())
            }
            Message::At(_, Edit::Set(id, value)) => {
                mute();
                store.set_property(mt, &node, id, value)
            }
            Message::At(_, Edit::Remove(id)) => {
                mute();
                store.remove_property(mt, &node, id).map(drop)
            }
            Message::At(_, Edit::Add(index, entries)) => {
                let child = install(store, entries);
                mute();
                store.add_child(mt, &node, &child, Some(index))
            }
            Message::At(_, Edit::RemoveChild(index)) => {
                let child = store.child(&node, index)?.ok_or(NOT_FOUND)?;
                mute();
                store.remove_child(mt, &node, &child)
            }
            Message::At(_, Edit::Move(from, to)) => {
                mute();
                store.move_child(mt, &node, from, to)
            }
        }
    };
    let result = match undo {
        Some(undo) => store.recorded(undo, change),
        None => change(),
    };
    store.rc().borrow_mut().mute = None; // left set by a mutation that changed nothing
    result
}
