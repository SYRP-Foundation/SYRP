// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The installed drivers, as the Windows registry lists them.

use syrp_device_api::{DeviceId, DeviceInfo};

use crate::driver::{AsioDriver, Catalog};
use crate::error::AsioError;

/// The drivers registered on this computer. Empty on every OS but Windows.
pub(crate) struct SystemCatalog;

impl Catalog for SystemCatalog {
    fn drivers(&self) -> Vec<DeviceInfo> {
        #[cfg(windows)]
        return list_drivers(registry_entries());
        #[cfg(not(windows))]
        Vec::new()
    }

    #[cfg(all(windows, feature = "asio-sdk"))]
    fn load(&self, id: &DeviceId) -> Result<Box<dyn AsioDriver>, AsioError> {
        crate::sdk::load(id)
    }

    #[cfg(not(all(windows, feature = "asio-sdk")))]
    fn load(&self, _id: &DeviceId) -> Result<Box<dyn AsioDriver>, AsioError> {
        Err(AsioError::new(
            crate::error::AsioErrorKind::BuiltWithoutSdk,
            "load driver",
        ))
    }
}

/// Name and class id of every subkey of the ASIO key; none if the key is missing, which is
/// normal on a computer without ASIO drivers. A 32-bit process sees the 32-bit drivers,
/// because Windows redirects the key.
#[cfg(windows)]
fn registry_entries() -> Vec<(String, String)> {
    let Ok(root) = windows_registry::LOCAL_MACHINE.open(r"SOFTWARE\ASIO") else {
        return Vec::new();
    };
    let Ok(names) = root.keys() else {
        return Vec::new();
    };
    names
        .filter_map(|name| {
            let clsid = root.open(&name).ok()?.get_string("CLSID").ok()?;
            Some((name, clsid))
        })
        .collect()
}

/// Turns registry entries into devices, sorted by name. Entries without a valid class id are
/// left out, and so is a second entry with the same class id: both would be the same device.
#[cfg(any(windows, test))]
pub(crate) fn list_drivers(mut entries: Vec<(String, String)>) -> Vec<DeviceInfo> {
    entries.sort();
    let mut devices: Vec<DeviceInfo> = Vec::new();
    for (name, clsid) in entries {
        let Some(id) = parse_clsid(&clsid) else {
            continue;
        };
        if devices.iter().all(|d| *d.id() != id) {
            devices.push(DeviceInfo::new(id, name));
        }
    }
    devices
}

/// `{8-4-4-4-12}` hexadecimal digits, in upper case so that an id does not depend on how an
/// installer spelled it.
#[cfg(any(windows, test))]
fn parse_clsid(text: &str) -> Option<DeviceId> {
    let text = text.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    let inner = text.strip_prefix('{')?.strip_suffix('}')?;
    let mut groups = inner.split('-');
    let valid = [8, 4, 4, 4, 12].iter().all(|len| {
        groups
            .next()
            .is_some_and(|g| g.len() == *len && g.bytes().all(|b| b.is_ascii_hexdigit()))
    }) && groups.next().is_none();
    valid.then(|| DeviceId::new(text.to_ascii_uppercase()))
}
