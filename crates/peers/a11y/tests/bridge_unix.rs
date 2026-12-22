//! The AT-SPI bridge, read over D-Bus the way a screen reader does.
#![cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]

use std::{
    process::Command,
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

use syrp_a11y::{ActionKind, Actions, Element, Role, TreeBuilder, bridge::unix::Bridge};
use syrp_geom::Rect;
use syrp_peer_api::{
    Event,
    accesskit::{Action, NodeId},
};
use zbus::{
    blocking::{Connection, Proxy, connection::Builder},
    zvariant::OwnedObjectPath,
};

const WAIT: Duration = Duration::from_secs(20);

/// An accessible object: the bus name of its application, and its path there.
type Object = (String, OwnedObjectPath);

fn window(label: &str) -> Element {
    Element::new(1, Role::Window)
        .with_title("Synth")
        .with_child(
            Element::new(2, Role::Button)
                .with_title(label)
                .with_bounds(Rect::new(10.0, 10.0, 80.0, 20.0))
                .with_actions(Actions::new().with(ActionKind::Press, || {})),
        )
}

fn event(events: &Receiver<Event>) -> Event {
    events.recv_timeout(WAIT).expect("the bridge reports")
}

/// Asks until the answer is there: the bridge works on another thread.
fn wait_for<T>(what: &str, mut ask: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(answer) = ask() {
            return answer;
        }
        assert!(start.elapsed() < WAIT, "no {what} in time");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn accessible(bus: &Connection, object: &Object, interface: &'static str) -> Proxy<'static> {
    Proxy::new(bus, object.0.clone(), object.1.clone(), interface).expect("a valid object")
}

fn children(bus: &Connection, object: &Object) -> Vec<Object> {
    accessible(bus, object, "org.a11y.atspi.Accessible")
        .call("GetChildren", &())
        .unwrap_or_default()
}

fn name(bus: &Connection, object: &Object) -> Option<String> {
    accessible(bus, object, "org.a11y.atspi.Accessible")
        .get_property("Name")
        .ok()
}

/// Runs in a D-Bus session of its own, so that it neither needs nor disturbs a desktop: the
/// accessibility bus would otherwise leave its address with the X server and its state in
/// the user's settings and runtime directory.
#[test]
fn b5_atspi_reads_the_tree_and_presses_a_button() {
    const INSIDE: &str = "SYRP_A11Y_PRIVATE_SESSION";
    if std::env::var_os(INSIDE).is_some() {
        return read_and_press();
    }
    let test = std::env::current_exe().expect("the test's own path");
    let runtime = std::env::temp_dir().join(format!("syrp-a11y-{}", std::process::id()));
    std::fs::create_dir_all(&runtime).expect("a directory for the session");
    let session = Command::new("dbus-run-session")
        .arg("--")
        .arg(test)
        .args(["--exact", "b5_atspi_reads_the_tree_and_presses_a_button"])
        .arg("--nocapture")
        .env(INSIDE, "1")
        .env("GSETTINGS_BACKEND", "memory")
        .env("XDG_RUNTIME_DIR", &runtime)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .status();
    // What the buses left there is of no use to anyone.
    let _ = std::fs::remove_dir_all(&runtime);
    match session {
        Ok(status) => assert!(status.success(), "the test failed in its D-Bus session"),
        Err(error) => eprintln!("skipped: no dbus-run-session here ({error})"),
    }
}

fn read_and_press() {
    let session = Connection::session().expect("dbus-run-session gives a session");
    let status = Proxy::new(&session, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Status")
        .expect("valid names");
    if let Err(error) = status.set_property("IsEnabled", false) {
        eprintln!("skipped: no accessibility bus here ({error})");
        return;
    }

    let (sender, events) = mpsc::channel();
    let mut bridge = Bridge::new(move |event| drop(sender.send(event)));
    let mut builder = TreeBuilder::new();
    bridge
        .update(builder.update(window("Play")).unwrap())
        .raise();
    bridge.set_focused(true).raise();
    assert!(
        events.recv_timeout(Duration::from_millis(300)).is_err(),
        "nobody is looking yet"
    );

    status.set_property("IsEnabled", true).unwrap();
    assert_eq!(event(&events), Event::AccessibilityActivated);
    // An update to the tree nobody has seen is dropped.
    bridge
        .update(builder.update(window("Pause")).unwrap())
        .raise();
    builder.activate();
    bridge
        .update(builder.update(window("Play")).unwrap())
        .raise();

    let address: String = Proxy::new(&session, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus")
        .and_then(|bus| bus.call("GetAddress", &()))
        .unwrap();
    let bus = Builder::address(address.as_str())
        .and_then(Builder::build)
        .unwrap();
    let desktop: Object = (
        "org.a11y.atspi.Registry".into(),
        OwnedObjectPath::try_from("/org/a11y/atspi/accessible/root").unwrap(),
    );
    let shown = wait_for("window", || {
        let apps = children(&bus, &desktop);
        let mut windows = apps.iter().flat_map(|app| children(&bus, app));
        windows.find(|window| name(&bus, window).as_deref() == Some("Synth"))
    });
    let button = children(&bus, &shown).remove(0);
    assert_eq!(name(&bus, &button).as_deref(), Some("Play"));

    bridge
        .update(builder.update(window("Stop")).unwrap())
        .raise();
    wait_for("new name", || {
        (name(&bus, &button)? == "Stop").then_some(())
    });

    let pressed: bool = accessible(&bus, &button, "org.a11y.atspi.Action")
        .call("DoAction", &(0i32))
        .unwrap();
    assert!(pressed);
    let Event::AccessibilityAction(request) = event(&events) else {
        panic!("an action was asked for");
    };
    assert_eq!(
        (request.action, request.target_node),
        (Action::Click, NodeId(2))
    );
    assert!(builder.handle(request).is_done());

    status.set_property("IsEnabled", false).unwrap();
    assert_eq!(event(&events), Event::AccessibilityDeactivated);
    bridge
        .update(builder.update(window("Play")).unwrap())
        .raise();

    // It starts over with a full tree when somebody looks again.
    status.set_property("IsEnabled", true).unwrap();
    assert_eq!(event(&events), Event::AccessibilityActivated);
    builder.activate();
    bridge
        .update(builder.update(window("Record")).unwrap())
        .raise();
    wait_for("window again", || {
        let apps = children(&bus, &desktop);
        let mut windows = apps.iter().flat_map(|app| children(&bus, app));
        let shown = windows.find(|window| name(&bus, window).as_deref() == Some("Synth"))?;
        let button = children(&bus, &shown).into_iter().next()?;
        (name(&bus, &button)? == "Record").then_some(())
    });
}
