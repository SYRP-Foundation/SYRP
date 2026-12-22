// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Runs this test binary again as the child process, so no test depends on a shell.
//!
//! Each test file has an ignored test `helper_main`. In a child it finds its mode and arguments
//! after `--` and never returns. Under a plain `--ignored` run it finds none and passes.

use syrp_process::{ChildProcess, ProcessError, Streams};

/// The argument list that starts this binary as a helper in `mode`.
pub fn helper_args(mode: &str, args: &[&str]) -> Vec<String> {
    let exe = std::env::current_exe().unwrap();
    let mut all = vec![exe.to_str().unwrap().to_owned()];
    // Everything after `--` is a name filter to the test harness, so it ignores ours.
    let harness = ["--ignored", "--exact", "--nocapture", "--", "helper_main"];
    all.extend(harness.map(str::to_owned));
    all.push(mode.to_owned());
    all.extend(args.iter().map(|a| (*a).to_owned()));
    all
}

/// Starts this binary as a helper in `mode`.
pub fn helper(mode: &str, args: &[&str], streams: Streams) -> Result<ChildProcess, ProcessError> {
    ChildProcess::start(&helper_args(mode, args), streams)
}

/// In a helper child, its mode and arguments.
pub fn helper_mode() -> Option<(String, Vec<String>)> {
    let mut args = std::env::args().skip_while(|a| a != "--").skip(2);
    Some((args.next()?, args.collect()))
}
