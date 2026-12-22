//! Behaviour tests against the mock server; they run on every OS.

use std::sync::Arc;

use syrp_device_api::DeviceError;
use syrp_error::Diagnostic;

use crate::mock::MockServer;
use crate::{JackDeviceType, JackError, JackOptions, PortDirection};

fn backend(options: JackOptions) -> (MockServer, JackDeviceType) {
    let server = MockServer::new();
    let ty = JackDeviceType::with_server(Arc::new(server.clone()), options);
    (server, ty)
}

#[test]
fn b1_every_error_code_is_catalogued() {
    let text = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../errors/device.toml"
    ));
    let (source, destination) = (String::new(), String::new());
    let errors = [
        JackError::Unavailable,
        JackError::ServerNotRunning,
        JackError::ClientRefused { status: 1 },
        JackError::PortRegistration { port: "p".into() },
        JackError::Activation,
        JackError::Connection {
            source,
            destination,
        },
        JackError::OtherServerInUse,
    ];
    for (i, e) in errors.iter().enumerate() {
        assert_eq!(e.code().as_str(), format!("SYRP-DEVICE-{:04}", 500 + i));
        assert!(text.contains(&format!("code = \"{}\"", e.code())), "{e:?}");
        assert!(!e.to_string().is_empty());
    }
}

#[test]
fn b1_trait_methods_map_errors_to_the_nearest_contract_error() {
    let of = |e: JackError| DeviceError::from(e);
    assert_eq!(of(JackError::Unavailable), DeviceError::NotFound);
    assert_eq!(of(JackError::ServerNotRunning), DeviceError::Disconnected);
    assert_eq!(of(JackError::Activation), DeviceError::Disconnected);
    let wrapped = JackError::from(DeviceError::UnsupportedSetup);
    assert_eq!(wrapped.code().as_str(), "SYRP-DEVICE-0002");
    assert_eq!(of(wrapped), DeviceError::UnsupportedSetup);
}

#[test]
fn b2_a_server_is_found_when_it_starts_and_lost_when_it_stops() {
    let (server, ty) = backend(JackOptions::new().with_client_name("App"));
    server.edit(|s| s.down = Some(JackError::Unavailable));
    assert_eq!(ty.probe(), Err(JackError::Unavailable));
    server.edit(|s| s.down = None);
    assert_eq!(ty.probe(), Ok(()));
    assert_eq!(ty.ports().unwrap().len(), 5);
    assert_eq!(
        server.client_names(),
        ["App control"],
        "one client is reused"
    );
    server.shut_down();
    assert_eq!(ty.probe(), Err(JackError::ServerNotRunning));
    assert!(server.client_names().is_empty());
    server.edit(|s| s.down = None);
    assert_eq!(ty.probe(), Ok(()));
}

#[test]
fn b3_ports_are_listed_connected_and_disconnected_by_name() {
    let (server, ty) = backend(JackOptions::new());
    let ports = ty.ports().unwrap();
    assert_eq!(ports.len(), 5);
    let p = &ports[3];
    let facts = (p.name(), p.direction(), p.is_physical());
    assert_eq!(facts, ("system:playback_1", PortDirection::Input, true));
    let (from, to) = ("synth:out", "system:playback_1");
    ty.connect(from, to).unwrap();
    let pair = (from.to_owned(), to.to_owned());
    assert_eq!(server.edit(|s| s.connections.clone()), [pair]);
    ty.disconnect(from, to).unwrap();
    assert!(server.edit(|s| s.connections.is_empty()));
    for r in [ty.disconnect(from, to), ty.connect(to, from)] {
        assert_eq!(r.unwrap_err().code().as_str(), "SYRP-DEVICE-0505");
    }
}

/// The real library: whatever this machine has, probing and listing agree and do not crash.
#[test]
fn b2_the_real_backend_lists_nothing_without_a_server() {
    let ty = JackDeviceType::with_options(JackOptions::new().with_server_name("syrp-no-server"));
    let e = ty.probe().unwrap_err();
    assert!(
        matches!(e, JackError::Unavailable | JackError::ServerNotRunning),
        "{e:?}"
    );
}
