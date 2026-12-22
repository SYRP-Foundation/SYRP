//! Embeds every `errors/<domain>.toml` in the binary, so a work package that adds an error
//! domain only has to add its file: `catalogue::SOURCES` is generated from the directory.

use std::{env, fs, path::PathBuf};

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let dir = manifest.join("../../../errors");
    println!("cargo:rerun-if-changed={}", dir.display());

    let mut domains: Vec<(String, PathBuf)> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .filter_map(|entry| {
            let path = entry.expect("readable directory entry").path();
            let stem = path.file_stem()?.to_str()?.to_owned();
            (path.extension()? == "toml").then_some((stem, path))
        })
        .collect();
    domains.sort();

    let mut out = String::from("&[\n");
    for (domain, path) in &domains {
        out.push_str(&format!("    ({domain:?}, include_str!({:?})),\n", path));
    }
    out.push_str("]\n");
    let dest = PathBuf::from(env::var_os("OUT_DIR").expect("set by cargo")).join("sources.rs");
    fs::write(dest, out).expect("OUT_DIR is writable");
}
