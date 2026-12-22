// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! With the `asio-sdk` feature on Windows, compiles `src/sdk/shim.cpp` against the user's ASIO
//! SDK. Otherwise does nothing.

#[cfg(feature = "asio-sdk")]
#[path = "src/sdk/locate.rs"]
mod locate;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    #[cfg(feature = "asio-sdk")]
    compile_shim();
}

#[cfg(feature = "asio-sdk")]
fn compile_shim() {
    println!("cargo::rerun-if-env-changed={}", locate::SDK_VARIABLE);
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let headers = match locate::sdk_headers(std::env::var_os(locate::SDK_VARIABLE)) {
        Ok(headers) => headers,
        Err(message) => {
            println!("cargo::error={message}");
            return;
        }
    };
    println!("cargo::rerun-if-changed=src/sdk");
    println!("cargo::rerun-if-changed={}", headers.display());
    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .include(headers)
        .file("src/sdk/shim.cpp")
        .compile("syrp_asio_shim");
    println!("cargo::rustc-link-lib=ole32");
    println!("cargo::rustc-link-lib=user32");
}
