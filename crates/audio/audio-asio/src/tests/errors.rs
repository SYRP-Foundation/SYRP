// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1: errors, and the build without the SDK.

use std::collections::BTreeSet;

use syrp_device_api::DeviceError;
use syrp_error::Diagnostic;

use crate::AsioErrorKind as Kind;
use crate::error::AsioError;

const KINDS: [Kind; 9] = [
    Kind::BuiltWithoutSdk,
    Kind::LoadFailed,
    Kind::InitFailed,
    Kind::CallFailed,
    Kind::HardwareMissing,
    Kind::DeviceInUse,
    Kind::UnsupportedSampleType,
    Kind::InvalidReport,
    Kind::ThreadFailed,
];

#[test]
fn b1_every_error_code_is_catalogued_in_this_crates_block() {
    let catalogue = include_str!("../../../../../errors/device.toml");
    let listed: BTreeSet<&str> = catalogue
        .lines()
        .filter_map(|line| line.strip_prefix("code = \"")?.strip_suffix('"'))
        .filter(|code| code.starts_with("SYRP-DEVICE-03"))
        .collect();
    let used: BTreeSet<&str> = KINDS
        .iter()
        .map(|kind| AsioError::new(*kind, "test").code().as_str())
        .collect();
    assert_eq!(used.len(), KINDS.len());
    assert_eq!(used, listed);
}

#[test]
fn b1_errors_carry_the_driver_code_and_map_to_the_nearest_contract_error() {
    let e = AsioError::with_code(Kind::CallFailed, "test", -997);
    assert_eq!(e.driver_code(), Some(-997));
    assert_eq!(
        e.to_string(),
        "test: the driver returned an error (ASIO error -997)"
    );
    assert_eq!(DeviceError::from(e), DeviceError::UnsupportedSetup);
    let e = AsioError::with_code(Kind::LoadFailed, "test", 0x8004_0154_u32 as i32);
    assert!(e.to_string().ends_with("(HRESULT 0x80040154)"), "{e}");
    let e = AsioError::with_code(Kind::HardwareMissing, "test", -1000);
    assert_eq!(e.to_device_error(), DeviceError::Disconnected);
    let e = AsioError::contract(DeviceError::NotOpen, "start");
    assert_eq!(e.to_device_error(), DeviceError::NotOpen);
    assert_eq!(e.code().as_str(), "SYRP-DEVICE-0003");
}

#[test]
fn b1_a_build_without_the_sdk_lists_drivers_but_cannot_load_one() {
    use crate::catalog::SystemCatalog;
    use crate::driver::Catalog;

    // On Windows this reads the registry; a CI machine usually has no drivers.
    let listed = SystemCatalog.drivers();
    assert!(cfg!(windows) || listed.is_empty());
    let id = syrp_device_api::DeviceId::new("{01234567-89AB-CDEF-0123-456789ABCDEF}");
    let e = SystemCatalog.load(&id).err().unwrap();
    assert_eq!(e.kind(), Kind::BuiltWithoutSdk);
    assert!(e.hint().unwrap().contains("SYRP_ASIO_SDK_DIR"));
}
