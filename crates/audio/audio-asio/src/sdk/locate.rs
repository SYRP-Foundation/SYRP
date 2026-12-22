// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Finds the user's ASIO SDK. Shared by the build script and the tests.

use std::ffi::OsString;
use std::path::PathBuf;

/// The environment variable that names the SDK's folder.
pub(crate) const SDK_VARIABLE: &str = "SYRP_ASIO_SDK_DIR";

/// The SDK's header folder, given the variable's value, or what to tell the user.
pub(crate) fn sdk_headers(value: Option<OsString>) -> Result<PathBuf, String> {
    let Some(value) = value.filter(|v| !v.is_empty()) else {
        return Err(format!(
            "the asio-sdk feature needs {SDK_VARIABLE} set to the folder of your copy of Steinberg's ASIO SDK"
        ));
    };
    let headers = PathBuf::from(value).join("common");
    if headers.join("iasiodrv.h").is_file() {
        Ok(headers)
    } else {
        Err(format!(
            "{SDK_VARIABLE} does not name an ASIO SDK: there is no iasiodrv.h in {}",
            headers.display()
        ))
    }
}
