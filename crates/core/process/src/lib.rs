// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The Syrp process layer (master plan §5.2, L2 Core).
//!
//! - [`ChildProcess`]: launches a program, captures its output without ever letting a full
//!   pipe stall it, waits for it with a timeout, and reads its exit code.
//!
//! `InterProcessLock`, `DynamicLibrary` and `Process` follow in later increments of WP-1.1-08.
//! Errors are [`ProcessError`], with codes `SYRP-PROCESS-*` in `errors/process.toml`. On targets
//! that cannot start processes (such as `wasm32`) starting one returns
//! [`ProcessError::Unsupported`].
//!
//! ```no_run
//! use syrp_process::{ChildProcess, Streams};
//! let child = ChildProcess::start(&["rustc", "--version"], Streams::BOTH)?;
//! println!("{}", child.read_all_process_output()?);
//! assert_eq!(child.exit_code(), Some(0));
//! # Ok::<(), syrp_process::ProcessError>(())
//! ```

mod child;
mod command_line;
mod error;
mod output;

pub use child::{ChildProcess, Streams};
pub use error::ProcessError;
pub use syrp_error::Diagnostic;
