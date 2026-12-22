// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The Syrp process layer (master plan §5.2, L2 Core).
//!
//! - [`ChildProcess`]: launches a program, captures its output without ever letting a full
//!   pipe stall it, waits for it with a timeout, and reads its exit code.
//! - [`InterProcessLock`]: a named lock that processes of one user exclude each other with. The
//!   OS releases it when its holder dies.
//! - [`DynamicLibrary`]: opens a shared library and looks up its [`Symbol`]s.
//! - [`Process`]: the current process: its priority, whether the user is working in it, whether
//!   a debugger is attached, ending it at once, and opening documents in other applications.
//!
//! Errors are [`ProcessError`], with codes `SYRP-PROCESS-*` in `errors/process.toml`. On targets
//! without the OS facility (such as `wasm32`) an operation returns [`ProcessError::Unsupported`].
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
mod library;
mod lock;
mod output;
mod process;

pub use child::{ChildProcess, Streams};
pub use error::ProcessError;
pub use library::{DynamicLibrary, Symbol};
pub use lock::{InterProcessLock, InterProcessLockGuard};
pub use process::{Process, ProcessPriority};
pub use syrp_error::Diagnostic;
