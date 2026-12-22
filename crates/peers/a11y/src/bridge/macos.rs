//! `NSAccessibility`, for macOS.

use std::{ffi::c_void, ptr::null_mut, rc::Rc};

use accesskit_macos::Adapter;
use objc2::rc::{Retained, WeakId};
use objc2_app_kit::NSView;
use objc2_foundation::{MainThreadMarker, NSPoint};
use syrp_geom::Point;
use syrp_peer_api::{Event, TreeUpdate, raw_window_handle::AppKitWindowHandle};

use super::{Handler, Notifications};
use crate::A11yError;

/// Makes an `NSView` accessible through `NSAccessibility`.
///
/// The peer keeps its view class, and answers `accessibilityChildren`,
/// `accessibilityFocusedUIElement` and `accessibilityHitTest:` with [`Bridge::children`],
/// [`Bridge::focused`] and [`Bridge::hit_test`]. The first query activates the bridge.
/// macOS does not say when assistive technology leaves, so it then stays active.
///
/// The queries return Objective-C objects as untyped pointers, so that a peer may use any
/// version of the Objective-C bindings. They are autoreleased: return them as they are.
///
/// ```no_run
/// use std::{ptr::NonNull, sync::mpsc};
/// use syrp_a11y::bridge::macos::Bridge;
/// use syrp_peer_api::raw_window_handle::AppKitWindowHandle;
/// # let view = NonNull::dangling();
/// let (events, queue) = mpsc::channel();
/// let view = AppKitWindowHandle::new(view); // the NSView
/// // SAFETY: the view is alive.
/// let bridge = unsafe { Bridge::new(view, false, move |event| drop(events.send(event))) }?;
/// # Ok::<(), syrp_a11y::A11yError>(())
/// ```
pub struct Bridge {
    adapter: Adapter,
    view: WeakId<NSView>,
    handler: Handler,
}

impl Bridge {
    /// A bridge for `view`, which has the keyboard focus if `focused`. It does not keep the
    /// view alive.
    ///
    /// `sink` is called on the main thread, and must only queue the event, as the
    /// [module documentation](super) says.
    ///
    /// # Safety
    /// `view` must point to an `NSView` that is alive during this call.
    ///
    /// # Errors
    /// [`A11yError::NotMainThread`] if this is not the main thread.
    ///
    /// ```
    /// use std::ptr::NonNull;
    /// use syrp_a11y::{A11yError, bridge::macos::Bridge};
    /// use syrp_peer_api::raw_window_handle::AppKitWindowHandle;
    /// let elsewhere = std::thread::spawn(|| {
    ///     let view = AppKitWindowHandle::new(NonNull::dangling());
    ///     // SAFETY: the view is not looked at on another thread than the main one.
    ///     unsafe { Bridge::new(view, false, |_event| {}) }.unwrap_err()
    /// });
    /// assert_eq!(elsewhere.join().unwrap(), A11yError::NotMainThread);
    /// ```
    pub unsafe fn new(
        view: AppKitWindowHandle,
        focused: bool,
        sink: impl Fn(Event) + 'static,
    ) -> Result<Self, A11yError> {
        if MainThreadMarker::new().is_none() {
            return Err(A11yError::NotMainThread);
        }
        let view = view.ns_view.as_ptr();
        let handler = Handler::new(Rc::new(sink));
        // SAFETY: the caller passes a live view, and this is the main thread.
        let adapter = unsafe { Adapter::new(view, focused, handler.clone()) };
        // SAFETY: the caller passes a live view.
        let view = unsafe { Retained::retain(view.cast::<NSView>()) }.ok_or(A11yError::NoWindow)?;
        Ok(Self {
            adapter,
            view: WeakId::from_retained(&view),
            handler,
        })
    }

    /// The answer to `accessibilityChildren`: an autoreleased `NSArray` of the top elements.
    ///
    /// ```no_run
    /// fn children(bridge: &mut syrp_a11y::bridge::macos::Bridge) -> *mut std::ffi::c_void {
    ///     bridge.children()
    /// }
    /// ```
    pub fn children(&mut self) -> *mut c_void {
        self.adapter.view_children(&mut self.handler).cast()
    }

    /// The answer to `accessibilityFocusedUIElement`: the autoreleased element with the
    /// focus, or null if no element in the view has it.
    ///
    /// ```no_run
    /// fn focused(bridge: &mut syrp_a11y::bridge::macos::Bridge) -> *mut std::ffi::c_void {
    ///     bridge.focused()
    /// }
    /// ```
    pub fn focused(&mut self) -> *mut c_void {
        self.adapter.focus(&mut self.handler).cast()
    }

    /// The answer to `accessibilityHitTest:`: the autoreleased element at `point`, in the
    /// screen coordinates AppKit passes. Null if the view is not in a window.
    ///
    /// ```no_run
    /// use syrp_geom::Point;
    /// fn at(bridge: &mut syrp_a11y::bridge::macos::Bridge) -> *mut std::ffi::c_void {
    ///     bridge.hit_test(Point::new(200.0, 300.0))
    /// }
    /// ```
    pub fn hit_test(&mut self, point: Point<f64>) -> *mut c_void {
        // The adapter takes for granted that there is a window.
        if self.view.load().and_then(|view| view.window()).is_none() {
            return null_mut();
        }
        let point = NSPoint::new(point.x, point.y);
        self.adapter.hit_test(point, &mut self.handler).cast()
    }

    /// Passes a tree on, or drops it if nobody is looking or a full tree is still to come.
    ///
    /// ```no_run
    /// use syrp_a11y::bridge::macos::Bridge;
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

    /// Says whether the view has the keyboard focus: it is the first responder of the key
    /// window.
    ///
    /// ```no_run
    /// fn became_first_responder(bridge: &mut syrp_a11y::bridge::macos::Bridge) {
    ///     bridge.set_focused(true).raise();
    /// }
    /// ```
    pub fn set_focused(&mut self, focused: bool) -> Notifications {
        Notifications {
            queued: self.adapter.update_view_focus_state(focused),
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
