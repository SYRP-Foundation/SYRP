//! Behaviour tests that run on every OS.

use syrp_device_api::DeviceError;
use syrp_error::Diagnostic;

use crate::JackError;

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
