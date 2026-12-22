//! UI Automation, for Windows.

use std::sync::Arc;

use accesskit_windows::Adapter;
use syrp_peer_api::{Event, TreeUpdate, raw_window_handle::Win32WindowHandle};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::WindowsAndMessaging::IsWindow,
};

use super::{Handler, Notifications};
use crate::A11yError;

/// Makes a window accessible through UI Automation.
///
/// The peer keeps its window procedure and passes `WM_GETOBJECT` to
/// [`Bridge::get_object`]. Windows does not say when assistive technology leaves, so the
/// bridge stays active once it is.
///
/// ```no_run
/// use std::{num::NonZeroIsize, sync::mpsc};
/// use syrp_a11y::bridge::windows::Bridge;
/// use syrp_peer_api::raw_window_handle::Win32WindowHandle;
/// # let hwnd = NonZeroIsize::MIN;
/// let (events, queue) = mpsc::channel();
/// let window = Win32WindowHandle::new(hwnd); // from CreateWindowExW
/// let bridge = Bridge::new(window, false, move |event| drop(events.send(event)))?;
/// # Ok::<(), syrp_a11y::A11yError>(())
/// ```
pub struct Bridge {
    adapter: Adapter,
    handler: Handler,
}

impl Bridge {
    /// A bridge for `window`, which has the keyboard focus if `focused`.
    ///
    /// Call it right after the window was created, and not while `WM_GETOBJECT` is handled:
    /// it starts UI Automation, which has to run before that message comes.
    ///
    /// `sink` may be called on another thread, and must only queue the event for the
    /// message thread, as the [module documentation](super) says.
    ///
    /// # Errors
    /// [`A11yError::NoWindow`] if `window` does not exist.
    ///
    /// ```
    /// use std::num::NonZeroIsize;
    /// use syrp_a11y::{A11yError, bridge::windows::Bridge};
    /// use syrp_peer_api::raw_window_handle::Win32WindowHandle;
    /// let nowhere = Win32WindowHandle::new(NonZeroIsize::MIN);
    /// let error = Bridge::new(nowhere, false, |_event| {}).unwrap_err();
    /// assert_eq!(error, A11yError::NoWindow);
    /// ```
    pub fn new(
        window: Win32WindowHandle,
        focused: bool,
        sink: impl Fn(Event) + Send + Sync + 'static,
    ) -> Result<Self, A11yError> {
        let hwnd = HWND(window.hwnd.get() as *mut _);
        // SAFETY: IsWindow takes any value and only says whether it names a window.
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            return Err(A11yError::NoWindow);
        }
        let handler = Handler::new(Arc::new(sink));
        Ok(Self {
            adapter: Adapter::new(hwnd, focused, handler.clone()),
            handler,
        })
    }

    /// Answers `WM_GETOBJECT`, given the message's parameters. `None` means that it asks for
    /// something else than the window's contents: pass it to `DefWindowProcW`.
    ///
    /// The first answer activates the bridge.
    ///
    /// ```no_run
    /// use std::cell::RefCell;
    /// use syrp_a11y::bridge::windows::Bridge;
    /// fn on_get_object(bridge: &RefCell<Bridge>, wparam: usize, lparam: isize) -> Option<isize> {
    ///     let reply = bridge.borrow_mut().get_object(wparam, lparam);
    ///     reply.map(|reply| reply.into_lresult()) // the bridge is not borrowed any more
    /// }
    /// ```
    pub fn get_object(&mut self, wparam: usize, lparam: isize) -> Option<ObjectReply> {
        let reply =
            self.adapter
                .handle_wm_getobject(WPARAM(wparam), LPARAM(lparam), &mut self.handler)?;
        Some(ObjectReply(Box::new(move || {
            let result: LRESULT = reply.into();
            result.0
        })))
    }

    /// Passes a tree on, or drops it if nobody is looking or a full tree is still to come.
    ///
    /// ```no_run
    /// use syrp_a11y::bridge::windows::Bridge;
    /// use syrp_peer_api::TreeUpdate;
    /// fn update_accessibility(bridge: &mut Bridge, update: TreeUpdate) {
    ///     bridge.update(update).raise();
    /// }
    /// ```
    pub fn update(&mut self, update: TreeUpdate) -> Notifications {
        let queued = if self.handler.gate.admits(&update) {
            self.adapter.update_if_active(|| update)
        } else {
            None
        };
        Notifications { queued }
    }

    /// Says whether the window has the keyboard focus, on `WM_SETFOCUS` and `WM_KILLFOCUS`.
    ///
    /// ```no_run
    /// fn on_set_focus(bridge: &mut syrp_a11y::bridge::windows::Bridge) {
    ///     bridge.set_focused(true).raise();
    /// }
    /// ```
    pub fn set_focused(&mut self, focused: bool) -> Notifications {
        Notifications {
            queued: self.adapter.update_window_focus_state(focused),
        }
    }
}

impl std::fmt::Debug for Bridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bridge")
            .field("gate", &self.handler.gate)
            .finish_non_exhaustive()
    }
}

/// The answer to a `WM_GETOBJECT` message, from [`Bridge::get_object`].
///
/// ```no_run
/// fn answer(reply: syrp_a11y::bridge::windows::ObjectReply) -> isize {
///     reply.into_lresult()
/// }
/// ```
#[must_use = "it is what the window procedure returns"]
pub struct ObjectReply(Box<dyn FnOnce() -> isize>);

impl ObjectReply {
    /// Hands the answer to UI Automation and returns the `LRESULT` for the window procedure
    /// to return. The window may get another `WM_GETOBJECT` meanwhile, so let go of any
    /// borrow or lock on the bridge first.
    ///
    /// ```no_run
    /// fn answer(reply: syrp_a11y::bridge::windows::ObjectReply) -> isize {
    ///     reply.into_lresult()
    /// }
    /// ```
    #[must_use]
    pub fn into_lresult(self) -> isize {
        (self.0)()
    }
}

impl std::fmt::Debug for ObjectReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObjectReply").finish_non_exhaustive()
    }
}
