//! AT-SPI over D-Bus, for Linux and the BSDs.

use std::sync::Arc;

use accesskit_unix::Adapter;
use syrp_geom::Rect;
use syrp_peer_api::{
    Event, TreeUpdate,
    accesskit::{self, Node, NodeId, TreeId, TreeInfo},
};

use super::{Gate, Handler, Notifications};

/// Makes a window accessible through AT-SPI.
///
/// AT-SPI addresses applications over D-Bus, not windows of the display server, so no
/// window handle is needed and the peer has no query to answer. Without a D-Bus session or
/// an accessibility bus the bridge stays inactive.
///
/// ```no_run
/// use std::sync::mpsc;
/// use syrp_a11y::{Element, Role, TreeBuilder, bridge::unix::Bridge};
/// use syrp_peer_api::Event;
/// let (events, queue) = mpsc::channel();
/// let mut bridge = Bridge::new(move |event| drop(events.send(event)));
/// let mut builder = TreeBuilder::new();
/// for event in queue {
///     if event == Event::AccessibilityActivated {
///         builder.activate();
///         let update = builder.update(Element::new(1, Role::Window).with_title("Synth"))?;
///         bridge.update(update).raise();
///     }
/// }
/// # Ok::<(), syrp_a11y::A11yError>(())
/// ```
pub struct Bridge {
    adapter: Adapter,
    gate: Arc<Gate>,
}

impl Bridge {
    /// A bridge for one window, without the keyboard focus. Assistive technology that is
    /// running already activates it at once.
    ///
    /// `sink` is called on another thread, and must only queue the event for the message
    /// thread, as the [module documentation](super) says.
    ///
    /// ```
    /// use syrp_a11y::bridge::unix::Bridge;
    /// let bridge = Bridge::new(|event| println!("{event:?}"));
    /// ```
    #[must_use]
    pub fn new(sink: impl Fn(Event) + Send + Sync + 'static) -> Self {
        let handler = Handler::new(Arc::new(sink));
        Self {
            gate: Arc::clone(&handler.gate),
            adapter: Adapter::new(handler.clone(), handler.clone(), handler),
        }
    }

    /// Passes a tree on, or drops it if nobody is looking or a full tree is still to come.
    ///
    /// ```
    /// use syrp_a11y::{Element, Role, TreeBuilder, bridge::unix::Bridge};
    /// let update = TreeBuilder::new().update(Element::new(1, Role::Window))?;
    /// Bridge::new(|_event| {}).update(update).raise();
    /// # Ok::<(), syrp_a11y::A11yError>(())
    /// ```
    pub fn update(&mut self, update: TreeUpdate) -> Notifications {
        if self.gate.admits(&update) {
            let gate = &self.gate;
            self.adapter.update_if_active(|| {
                // Assistive technology may have left and come back on the other thread
                // since the check above. It cannot now, as the adapter is locked.
                if gate.admits(&update) {
                    update
                } else {
                    empty_window()
                }
            });
        }
        Notifications {}
    }

    /// Says whether the window has the keyboard focus.
    ///
    /// ```
    /// syrp_a11y::bridge::unix::Bridge::new(|_event| {}).set_focused(true).raise();
    /// ```
    pub fn set_focused(&mut self, focused: bool) -> Notifications {
        self.adapter.update_window_focus_state(focused);
        Notifications {}
    }

    /// Says where the window is on the screen, with its frame and without, in physical
    /// pixels. X11 only: a Wayland client cannot know, and leaves it out.
    ///
    /// ```
    /// use syrp_geom::Rect;
    /// let mut bridge = syrp_a11y::bridge::unix::Bridge::new(|_event| {});
    /// let frame = Rect::new(100.0, 100.0, 640.0, 510.0);
    /// bridge.set_window_bounds(frame, Rect::new(100.0, 130.0, 640.0, 480.0));
    /// ```
    pub fn set_window_bounds(&mut self, outer: Rect<f64>, inner: Rect<f64>) {
        let rect = |r: Rect<f64>| accesskit::Rect::new(r.x(), r.y(), r.right(), r.bottom());
        self.adapter
            .set_root_window_bounds(rect(outer), rect(inner));
    }
}

/// A window with nothing in it, shown until the peer sends a tree. Its id is one that no
/// tree builder gives out.
fn empty_window() -> TreeUpdate {
    let id = NodeId(u64::MAX);
    TreeUpdate {
        nodes: vec![(id, Node::new(accesskit::Role::Window))],
        tree: Some(TreeInfo::new(id)),
        tree_id: TreeId::ROOT,
        focus: id,
    }
}

impl std::fmt::Debug for Bridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bridge")
            .field("gate", &self.gate)
            .finish_non_exhaustive()
    }
}
