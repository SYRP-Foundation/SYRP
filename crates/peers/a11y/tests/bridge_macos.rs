//! The `NSAccessibility` bridge, on a real view. AppKit wants the main thread, so this file
//! has a `main` of its own in place of the test harness, and answers `--list` like it.

const TEST: &str = "b5_appkit_queries_activate_the_bridge_and_find_elements";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|arg| arg == flag);
    let skipped = args
        .iter()
        .any(|arg| !arg.starts_with('-') && !TEST.contains(arg.as_str()) && arg != "terse");
    if has("--list") {
        if !has("--ignored") {
            println!("{TEST}: test");
        }
    } else if !skipped && !has("--ignored") {
        #[cfg(target_os = "macos")]
        macos::run();
        #[cfg(not(target_os = "macos"))]
        eprintln!("skipped: not macOS");
        println!("test {TEST} ... ok");
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::{cell::RefCell, ffi::c_void, ptr::NonNull, rc::Rc};

    use objc2::{msg_send_id, rc::Retained, runtime::NSObject};
    use objc2_app_kit::{NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask};
    use objc2_foundation::{MainThreadMarker, NSArray, NSPoint, NSRect, NSSize, NSString};
    use syrp_a11y::{A11yError, Element, Role, State, TreeBuilder, bridge::macos::Bridge};
    use syrp_error::Diagnostic;
    use syrp_geom::{Point, Rect};
    use syrp_peer_api::{Event, raw_window_handle::AppKitWindowHandle};

    /// A 200 by 100 window whose lower half, in the peer's coordinates, is a button.
    fn synth(label: &str) -> Element {
        let state = State::new().with_focusable().with_focused();
        let button = Element::new(2, Role::Button)
            .with_title(label)
            .with_state(state)
            .with_bounds(Rect::new(0.0, 50.0, 200.0, 50.0));
        Element::new(1, Role::Window)
            .with_title("Synth")
            .with_bounds(Rect::new(0.0, 0.0, 200.0, 100.0))
            .with_child(button)
    }

    fn label(element: *mut c_void) -> String {
        assert!(!element.is_null(), "an element was found");
        // SAFETY: the bridge returned a live, autoreleased accessibility element.
        let element = unsafe { &*element.cast::<NSObject>() };
        // SAFETY: `accessibilityLabel` returns a string or nil on every element.
        let label: Option<Retained<NSString>> =
            unsafe { msg_send_id![element, accessibilityLabel] };
        label.map(|label| label.to_string()).unwrap_or_default()
    }

    pub fn run() {
        let mtm = MainThreadMarker::new().expect("main runs on the main thread");
        let frame = NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(200.0, 100.0));
        // SAFETY: a new view on the main thread.
        let view = unsafe { NSView::initWithFrame(mtm.alloc(), frame) };
        let handle = AppKitWindowHandle::new(NonNull::from(&*view).cast());

        let elsewhere = std::thread::spawn(|| {
            let nothing = AppKitWindowHandle::new(NonNull::dangling());
            // SAFETY: the view is only looked at on the main thread.
            unsafe { Bridge::new(nothing, false, |_| {}) }.unwrap_err()
        });
        let error = elsewhere.join().unwrap();
        assert_eq!(error, A11yError::NotMainThread);
        assert_eq!(error.code().as_str(), "SYRP-ACCESS-0002");

        let events = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&events);
        // SAFETY: the view is alive.
        let bridge = unsafe { Bridge::new(handle, true, move |e| sink.borrow_mut().push(e)) };
        let mut bridge = bridge.unwrap();
        let mut builder = TreeBuilder::new();

        bridge
            .update(builder.update(synth("Play")).unwrap())
            .raise();
        assert!(bridge.hit_test(Point::new(1.0, 1.0)).is_null(), "no window");
        assert!(events.borrow().is_empty(), "nobody is looking yet");

        // SAFETY: the array is live and autoreleased, and holds objects.
        let count = |bridge: &mut Bridge| unsafe {
            (*bridge.children().cast::<NSArray<NSObject>>()).count()
        };
        count(&mut bridge);
        assert_eq!(*events.borrow(), [Event::AccessibilityActivated]);
        assert!(bridge.focused().is_null(), "there is no tree yet");

        bridge
            .update(builder.update(synth("Pause")).unwrap())
            .raise(); // dropped
        builder.activate();
        // SAFETY: a new window on the main thread, not released when closed.
        let window = unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                mtm.alloc(),
                frame,
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::NSBackingStoreBuffered,
                true,
            );
            window.setReleasedWhenClosed(false);
            window
        };
        window.setContentView(Some(&view));
        builder.set_scale_factor(window.backingScaleFactor());
        bridge
            .update(builder.update(synth("Play")).unwrap())
            .raise();
        assert!(count(&mut bridge) > 0);
        assert_eq!(label(bridge.focused()), "Play");

        bridge
            .update(builder.update(synth("Stop")).unwrap())
            .raise();
        assert_eq!(label(bridge.focused()), "Stop");
        // Screen coordinates go up, so the lower half is the one with the smaller y.
        assert_eq!(label(bridge.hit_test(Point::new(150.0, 120.0))), "Stop");
        assert_ne!(label(bridge.hit_test(Point::new(150.0, 180.0))), "Stop");

        bridge.set_focused(false).raise();
        assert_eq!(events.borrow().len(), 1, "it is activated only once");
    }
}
