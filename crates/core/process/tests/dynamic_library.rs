// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3: opening libraries and finding symbols, with the platform's C runtime.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]

use syrp_process::{Diagnostic, DynamicLibrary, Symbol};

#[cfg(target_os = "linux")]
const RUNTIME: (&str, &str) = ("libc.so.6", "getpid");
#[cfg(target_os = "macos")]
const RUNTIME: (&str, &str) = ("/usr/lib/libSystem.B.dylib", "getpid");
#[cfg(windows)]
const RUNTIME: (&str, &str) = ("kernel32.dll", "GetCurrentProcessId");

type ProcessId = extern "system" fn() -> u32;

#[test]
fn b3_opens_the_c_runtime_and_calls_a_function() {
    let library = DynamicLibrary::open(RUNTIME.0).unwrap();
    assert!(!library.native_handle().is_null());
    // SAFETY: both functions take nothing and return the process id, a 32-bit integer, and
    // "system" is the platform's C calling convention for them.
    let id: Symbol<'_, ProcessId> = unsafe { library.symbol(RUNTIME.1) }.unwrap();
    assert_eq!(id(), std::process::id());
}

#[test]
fn b3_a_library_can_be_used_and_closed_on_another_thread() {
    let library = DynamicLibrary::open(RUNTIME.0).unwrap();
    let id = std::thread::spawn(move || {
        // SAFETY: as in the test above.
        unsafe { library.symbol::<ProcessId>(RUNTIME.1) }.unwrap()()
    });
    assert_eq!(id.join().unwrap(), std::process::id());
}

#[test]
fn b3_a_missing_library_is_a_coded_error_with_the_os_message() {
    for name in [
        "syrp-no-such-library",
        "/no/such/folder/library",
        "",
        "a\0b",
    ] {
        let err = DynamicLibrary::open(name).unwrap_err();
        assert_eq!(err.code().as_str(), "SYRP-PROCESS-0009", "{name:?}");
    }
    let err = DynamicLibrary::open("syrp-no-such-library").unwrap_err();
    if cfg!(windows) {
        let os = std::io::Error::from_raw_os_error(err.os_error().unwrap());
        assert!(err.to_string().contains(&os.to_string()), "{err}");
    } else {
        // The loader's message repeats the name after ours.
        let text = err.to_string();
        assert!(text.matches("syrp-no-such-library").count() >= 2, "{text}");
    }
}

#[test]
fn b3_a_missing_symbol_is_a_coded_error_with_the_os_message() {
    let library = DynamicLibrary::open(RUNTIME.0).unwrap();
    for name in ["syrp_no_such_symbol", "a\0b"] {
        // SAFETY: the lookup fails, so no pointer is ever made.
        let err = unsafe { library.symbol::<ProcessId>(name) }.unwrap_err();
        assert_eq!(err.code().as_str(), "SYRP-PROCESS-0010", "{name:?}");
    }
    // SAFETY: as above.
    let err = unsafe { library.symbol::<ProcessId>("syrp_no_such_symbol") }.unwrap_err();
    if cfg!(windows) {
        assert!(err.os_error().is_some());
    } else {
        let text = err.to_string();
        assert!(text.matches("syrp_no_such_symbol").count() >= 2, "{text}");
    }
}
