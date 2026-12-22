//! What a peer holds to make its window accessible: one `Bridge` per platform, over the
//! AccessKit adapter for it. Only the module for the platform being built exists.
//!
//! | Module | Speaks | The peer calls it from |
//! |---|---|---|
//! | `bridge::windows` | UI Automation | `WM_GETOBJECT` |
//! | `bridge::macos` | `NSAccessibility` | the view's children, focus and hit-test queries |
//! | `bridge::unix` | AT-SPI over D-Bus | nowhere: it answers on a thread of its own |
//!
//! They work alike. `new` takes the native handle and a sink for
//! [`Event`]s: [`Event::AccessibilityActivated`] once assistive technology looks at the
//! window, [`Event::AccessibilityAction`] when it asks for something, and
//! [`Event::AccessibilityDeactivated`] when it left, which only Linux and the BSDs report.
//! `update` passes a [`TreeUpdate`] on and `set_focused` whether the window has the keyboard
//! focus. Both return [`Notifications`] to raise.
//!
//! Updates are dropped until accessibility is active, and from there until the first full
//! one, so a peer can pass on all it is given.
//!
//! **The sink must only queue the event** and return. It runs inside a bridge call or, on
//! Windows and Linux, on another thread while the bridge is locked, so it must not call the
//! bridge, wait for the message thread or run application code.

use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

use syrp_peer_api::{ActionRequest, Event, TreeUpdate, accesskit};

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
pub mod unix;
#[cfg(windows)]
pub mod windows;

/// What to tell assistive technology about a change. Nothing is told until
/// [`Notifications::raise`].
///
/// The operating system may query the window while they are raised, so a peer first lets go
/// of any borrow or lock its accessibility queries need.
///
/// ```
/// # #[cfg(target_os = "linux")] {
/// use std::cell::RefCell;
/// use syrp_a11y::bridge::unix::Bridge;
/// let bridge = RefCell::new(Bridge::new(|_event| {}));
/// let notifications = bridge.borrow_mut().set_focused(true);
/// notifications.raise(); // the bridge is not borrowed any more
/// # }
/// ```
#[must_use = "assistive technology hears of the change once they are raised"]
pub struct Notifications {
    #[cfg(windows)]
    queued: Option<accesskit_windows::QueuedEvents>,
    #[cfg(target_os = "macos")]
    queued: Option<accesskit_macos::QueuedEvents>,
}

impl Notifications {
    /// Tells assistive technology. Call it on the thread the window belongs to. On Linux
    /// and the BSDs there is nothing left to do by then.
    ///
    /// ```
    /// # #[cfg(target_os = "linux")]
    /// syrp_a11y::bridge::unix::Bridge::new(|_event| {}).set_focused(true).raise();
    /// ```
    pub fn raise(self) {
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(queued) = self.queued {
            queued.raise();
        }
    }
}

impl std::fmt::Debug for Notifications {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Notifications").finish_non_exhaustive()
    }
}

/// Whether updates may pass. The adapters take a missing first full tree badly, so one is
/// waited for after each activation.
#[derive(Debug, Default)]
struct Gate(AtomicU8);

const INACTIVE: u8 = 0;
const WAITING: u8 = 1;
const OPEN: u8 = 2;

impl Gate {
    fn activate(&self) {
        self.0.store(WAITING, Ordering::Release);
    }

    #[cfg(any(test, not(any(windows, target_os = "macos"))))]
    fn deactivate(&self) {
        self.0.store(INACTIVE, Ordering::Release);
    }

    /// Whether `update` may pass. A full one opens the gate for those after it.
    fn admits(&self, update: &TreeUpdate) -> bool {
        match self.0.load(Ordering::Acquire) {
            INACTIVE => false,
            WAITING if update.tree.is_none() => false,
            _ => {
                self.0.store(OPEN, Ordering::Release);
                true
            }
        }
    }
}

/// AppKit works on the main thread alone, so the sink need not be `Send` there.
#[cfg(target_os = "macos")]
type Sink = std::rc::Rc<dyn Fn(Event)>;
#[cfg(not(target_os = "macos"))]
type Sink = Arc<dyn Fn(Event) + Send + Sync>;

/// Turns the adapter's calls into events for the peer.
#[derive(Clone)]
struct Handler {
    gate: Arc<Gate>,
    sink: Sink,
}

impl Handler {
    fn new(sink: Sink) -> Self {
        Self {
            gate: Arc::default(),
            sink,
        }
    }
}

impl accesskit::ActivationHandler for Handler {
    /// Asks the peer for a tree. The adapter shows an empty window until it comes.
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.gate.activate();
        (self.sink)(Event::AccessibilityActivated);
        None
    }
}

impl accesskit::ActionHandler for Handler {
    fn do_action(&mut self, request: ActionRequest) {
        (self.sink)(Event::AccessibilityAction(request));
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
impl accesskit::DeactivationHandler for Handler {
    fn deactivate_accessibility(&mut self) {
        self.gate.deactivate();
        (self.sink)(Event::AccessibilityDeactivated);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Element, Role, TreeBuilder};

    #[test]
    fn b5_updates_wait_for_activation_and_then_for_a_full_tree() {
        let gate = Gate::default();
        let mut builder = TreeBuilder::new();
        let window = |title: &str| Element::new(1, Role::Window).with_title(title);
        let full = builder.update(window("a")).unwrap();
        let partial = builder.update(window("b")).unwrap();
        assert!(!gate.admits(&full), "nobody is looking");

        gate.activate();
        assert!(!gate.admits(&partial), "it changes a tree nobody has");
        assert!(gate.admits(&full));
        assert!(gate.admits(&partial));
        assert!(gate.admits(&full), "a new root sends the whole tree again");

        gate.activate();
        assert!(!gate.admits(&partial), "activated again");
        gate.deactivate();
        assert!(!gate.admits(&full));
    }
}
