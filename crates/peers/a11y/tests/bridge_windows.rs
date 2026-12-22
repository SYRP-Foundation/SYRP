//! The UI Automation bridge, on a real window that is never shown.
#![cfg(windows)]

use std::{cell::RefCell, num::NonZeroIsize, sync::mpsc};

use syrp_a11y::{A11yError, Element, Role, TreeBuilder, bridge::windows::Bridge};
use syrp_error::Diagnostic;
use syrp_peer_api::{Event, raw_window_handle::Win32WindowHandle};
use windows::{
    Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
        },
    },
    core::w,
};

/// What UI Automation asks for the root element with, as `WM_GETOBJECT`'s second parameter.
const UIA_ROOT_OBJECT: isize = -25;
/// The caret, one of the older ids that are not the window's contents.
const OBJECT_CARET: isize = -8;

fn window() -> Option<(HWND, Win32WindowHandle)> {
    // SAFETY: a plain window of a system class, with no parameters that point anywhere.
    let created = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("Synth"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            200,
            100,
            None,
            None,
            None,
            None,
        )
    };
    match created {
        Ok(hwnd) => {
            let handle = NonZeroIsize::new(hwnd.0 as isize).expect("a window was made");
            Some((hwnd, Win32WindowHandle::new(handle)))
        }
        Err(error) => {
            eprintln!("skipped: no window system here ({error})");
            None
        }
    }
}

fn synth(label: &str) -> Element {
    Element::new(1, Role::Window)
        .with_title("Synth")
        .with_child(Element::new(2, Role::Button).with_title(label))
}

#[test]
fn b5_uia_activates_the_bridge_and_takes_a_tree() {
    let Some((hwnd, handle)) = window() else {
        return;
    };
    let (sender, events) = mpsc::channel();
    let bridge = Bridge::new(handle, true, move |event| drop(sender.send(event))).unwrap();
    let bridge = RefCell::new(bridge);
    let mut builder = TreeBuilder::new();
    let mut update = |label: &str, full: bool| {
        if full {
            builder.activate();
        }
        let update = builder.update(synth(label)).unwrap();
        let notifications = bridge.borrow_mut().update(update);
        notifications.raise();
    };
    update("Play", true);
    assert!(events.try_recv().is_err(), "nobody is looking yet");

    let ask = |object| {
        let reply = bridge.borrow_mut().get_object(0, object);
        reply.map(|reply| reply.into_lresult())
    };
    assert_eq!(ask(OBJECT_CARET), None, "left to the default procedure");
    assert!(events.try_recv().is_err());
    assert!(ask(UIA_ROOT_OBJECT).is_some_and(|result| result != 0));
    assert_eq!(events.try_recv(), Ok(Event::AccessibilityActivated));

    update("Pause", false); // changes a tree nobody has seen: dropped
    update("Play", true);
    update("Stop", false);
    let notifications = bridge.borrow_mut().set_focused(false);
    notifications.raise();
    assert!(ask(UIA_ROOT_OBJECT).is_some_and(|result| result != 0));
    assert!(events.try_recv().is_err(), "it is activated only once");

    // SAFETY: this thread made the window and nothing uses it any more.
    unsafe { DestroyWindow(hwnd) }.unwrap();
}

#[test]
fn b5_a_bridge_needs_a_window_that_exists() {
    let Some((hwnd, handle)) = window() else {
        return;
    };
    // SAFETY: this thread made the window and nothing uses it any more.
    unsafe { DestroyWindow(hwnd) }.unwrap();
    let error = Bridge::new(handle, false, |_| {}).unwrap_err();
    assert_eq!(error, A11yError::NoWindow);
    assert_eq!(error.code().as_str(), "SYRP-ACCESS-0001");
}
