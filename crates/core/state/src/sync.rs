//! Keeping a copy of a subtree in step: [`Synchroniser`] and its message format.
//!
//! A [`Synchroniser`] turns every change under a root node into one byte message and hands it
//! to a sink. The caller carries the messages, in order, to wherever the copy lives, for
//! example another process.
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

use crate::StateError;
use crate::binary::{encode_tree, put_blob, put_count, put_property};
use crate::log::Change;
use crate::node::{NodeKey, NodeRef};
use crate::store::{Inner, Store};

const MAGIC: [u8; 4] = *b"SyrM";
const VERSION: u16 = 1;

const FULL_SYNC: u8 = 1;
const PROPERTY_SET: u8 = 2;
const PROPERTY_REMOVED: u8 = 3;
const CHILD_ADDED: u8 = 4;
const CHILD_REMOVED: u8 = 5;
const CHILD_MOVED: u8 = 6;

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
        for slot in syncs.iter_mut().filter(|s| s.error.is_none()) {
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
