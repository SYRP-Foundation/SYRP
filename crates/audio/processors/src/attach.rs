// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ParamAttachment`]: connects one parameter of a [`ParamTree`] to a control.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::{Rc, Weak};

use syrp_loop_api::MessageThread;
use syrp_state::{Change, Store, Subscription, UndoManager};

use crate::param_tree::Tree;
use crate::{ParamTree, ParamTreeError};

/// The caller's function and what it was last told.
struct Callback {
    f: RefCell<Box<dyn FnMut(f32)>>,
    told: Cell<f32>,
}

impl Callback {
    /// Calls the function with the present value if it does not know it. If the function changes
    /// the parameter itself, it is called again until it knows the outcome.
    fn update(&self, tree: &Tree, at: usize) {
        // Busy: the call further up the stack sees to it.
        let Ok(mut f) = self.f.try_borrow_mut() else {
            return;
        };
        loop {
            let value = tree.known(at);
            if self.told.replace(value) == value {
                return;
            }
            f(value);
        }
    }

    /// Makes the next `update` call the function in any case, except from within itself, where
    /// that would never end.
    fn forget(&self) {
        if self.f.try_borrow_mut().is_ok() {
            self.told.set(f32::NAN);
        }
    }
}

/// Keeps a control and a parameter the same: calls a function when the parameter changes, and
/// passes the user's changes on, with gestures and undo.
///
/// The function runs on the message thread with the plain value, whoever made the change: the
/// host's changes within one [`ParamTree::TICK`], those made with [`ParamTree::set`], an
/// attachment, undo or an edit of the store at once. It is called once per new value, and not
/// while the attachment is made: call [`send_initial_update`](Self::send_initial_update) when the
/// control is ready.
///
/// Dropping the attachment ends the calls, and a gesture that it started and did not end. An
/// attachment that outlives its [`ParamTree`] does nothing.
///
/// Attachments for particular widgets are built on this one, elsewhere.
/// ```
/// use std::{cell::Cell, rc::Rc};
/// # use syrp_loop_api::MessageThread;
/// use syrp_processors::{ParamAttachment, ParamTree, ParamTreeError};
/// # fn f(mt: &MessageThread<'_>, tree: &ParamTree) -> Result<(), ParamTreeError> {
/// let slider = Rc::new(Cell::new(0.0f32));
/// let position = Rc::clone(&slider);
/// let gain = ParamAttachment::new(mt, tree, "gain", move |value| position.set(value))?;
/// gain.send_initial_update(mt);
///
/// // The user drags the slider:
/// gain.begin_gesture(mt, None);
/// gain.set_value_as_part_of_gesture(mt, 0.25, None)?;
/// gain.set_value_as_part_of_gesture(mt, 0.5, None)?;
/// gain.end_gesture(mt, None);
/// # Ok(()) }
/// ```
#[doc(alias = "ParameterAttachment")]
pub struct ParamAttachment {
    tree: Weak<Tree>,
    /// Where the parameter is in the tree.
    at: usize,
    callback: Rc<Callback>,
    /// Whether this attachment started the gesture that is going on.
    in_gesture: Cell<bool>,
    _subscription: Subscription,
}

impl ParamAttachment {
    /// Calls `on_change` from now on whenever the parameter `id` of `tree` changes.
    ///
    /// Fails with [`ParamTreeError::UnknownParam`].
    /// ```
    /// # use syrp_processors::{ParamAttachment, ParamTree};
    /// # fn f(mt: &syrp_loop_api::MessageThread<'_>, tree: &ParamTree) {
    /// let mute = ParamAttachment::new(mt, tree, "mute", |on| println!("mute: {}", on >= 0.5));
    /// # }
    /// ```
    pub fn new(
        mt: &MessageThread<'_>,
        tree: &ParamTree,
        id: &str,
        on_change: impl FnMut(f32) + 'static,
    ) -> Result<Self, ParamTreeError> {
        let tree = tree.shared();
        let unknown = || ParamTreeError::UnknownParam(id.to_owned());
        let at = tree.position(id).ok_or_else(unknown)?;
        let callback = Rc::new(Callback {
            f: RefCell::new(Box::new(on_change)),
            told: Cell::new(tree.known(at)),
        });
        // The store's listener holds both weakly, so a function that owns the attachment, or the
        // tree, makes no cycle through it.
        let weak = (Rc::downgrade(tree), Rc::downgrade(&callback));
        let listener = move |_: &Store, _: &MessageThread<'_>, _: &Change| {
            if let (Some(tree), Some(callback)) = (weak.0.upgrade(), weak.1.upgrade()) {
                callback.update(&tree, at);
            }
        };
        Ok(Self {
            at,
            callback,
            in_gesture: Cell::new(false),
            _subscription: tree.subscribe(mt, at, listener)?,
            tree: Rc::downgrade(tree),
        })
    }

    /// Calls the function with the present value, known or not, to set up the control. Does
    /// nothing if the function itself calls it.
    /// ```
    /// # fn f(mt: &syrp_loop_api::MessageThread<'_>, gain: &syrp_processors::ParamAttachment) {
    /// gain.send_initial_update(mt);
    /// # }
    /// ```
    #[doc(alias = "sendInitialUpdate")]
    pub fn send_initial_update(&self, mt: &MessageThread<'_>) {
        if let Some(tree) = self.tree.upgrade() {
            self.callback.forget();
            tree.pull(mt, self.at);
            self.callback.update(&tree, self.at);
        }
    }

    /// Sets the parameter in a gesture of its own, for a change made in one go, such as a click
    /// on a button. With an undo manager it is a transaction of its own, under the parameter's
    /// name. While a gesture is going on it is a part of that one instead.
    ///
    /// Takes the plain value, like the next. Fails with [`ParamTreeError::State`] if the undo
    /// manager belongs to another store; the value is then as it was.
    /// ```
    /// # fn f(mt: &syrp_loop_api::MessageThread<'_>, mute: &syrp_processors::ParamAttachment, undo: &mut syrp_state::UndoManager) -> Result<(), syrp_processors::ParamTreeError> {
    /// mute.set_value_as_complete_gesture(mt, 1.0, Some(undo))?;
    /// # Ok(()) }
    /// ```
    #[doc(alias = "setValueAsCompleteGesture")]
    pub fn set_value_as_complete_gesture(
        &self,
        mt: &MessageThread<'_>,
        value: f64,
        mut undo: Option<&mut UndoManager>,
    ) -> Result<(), ParamTreeError> {
        let Some(tree) = self.tree.upgrade() else {
            return Ok(());
        };
        let started = tree.begin_gesture(self.at, undo.as_deref_mut());
        let set = tree.set(mt, self.at, value, undo.as_deref_mut());
        if started {
            tree.end_gesture(self.at, undo);
        }
        Ok(set?)
    }

    /// Starts a gesture, for example when the mouse goes down on a slider. See
    /// [`ParamTree::begin_gesture`].
    /// ```
    /// # fn f(mt: &syrp_loop_api::MessageThread<'_>, gain: &syrp_processors::ParamAttachment, undo: &mut syrp_state::UndoManager) {
    /// gain.begin_gesture(mt, Some(undo));
    /// # }
    /// ```
    #[doc(alias = "beginGesture")]
    pub fn begin_gesture(&self, _: &MessageThread<'_>, undo: Option<&mut UndoManager>) {
        if let Some(tree) = self.tree.upgrade()
            && tree.begin_gesture(self.at, undo)
        {
            self.in_gesture.set(true);
        }
    }

    /// Sets the parameter during a gesture. See [`ParamTree::set`], also for the error.
    /// ```
    /// # fn f(mt: &syrp_loop_api::MessageThread<'_>, gain: &syrp_processors::ParamAttachment) -> Result<(), syrp_processors::ParamTreeError> {
    /// gain.set_value_as_part_of_gesture(mt, 0.5, None)?;
    /// # Ok(()) }
    /// ```
    #[doc(alias = "setValueAsPartOfGesture")]
    pub fn set_value_as_part_of_gesture(
        &self,
        mt: &MessageThread<'_>,
        value: f64,
        undo: Option<&mut UndoManager>,
    ) -> Result<(), ParamTreeError> {
        match self.tree.upgrade() {
            Some(tree) => Ok(tree.set(mt, self.at, value, undo)?),
            None => Ok(()),
        }
    }

    /// Ends the gesture that this attachment started, for example when the mouse goes up. Does
    /// nothing if it started none.
    /// ```
    /// # fn f(mt: &syrp_loop_api::MessageThread<'_>, gain: &syrp_processors::ParamAttachment, undo: &mut syrp_state::UndoManager) {
    /// gain.end_gesture(mt, Some(undo));
    /// # }
    /// ```
    #[doc(alias = "endGesture")]
    pub fn end_gesture(&self, _: &MessageThread<'_>, undo: Option<&mut UndoManager>) {
        self.finish(undo);
    }

    fn finish(&self, undo: Option<&mut UndoManager>) {
        if let (true, Some(tree)) = (self.in_gesture.take(), self.tree.upgrade()) {
            tree.end_gesture(self.at, undo);
        }
    }
}

impl Drop for ParamAttachment {
    fn drop(&mut self) {
        self.finish(None);
    }
}

impl fmt::Debug for ParamAttachment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParamAttachment")
            .field("value", &self.callback.told.get())
            .field("in_gesture", &self.in_gesture.get())
            .finish_non_exhaustive()
    }
}
