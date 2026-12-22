// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The crate's error type and its `SYRP-PROCESS-*` codes (catalogued in `errors/process.toml`).

use std::borrow::Cow;
use std::{fmt, io};

use syrp_error::{Diagnostic, ErrorCode};

/// What the OS said, before it becomes a [`ProcessError`] with its context.
pub(crate) struct Refusal {
    pub(crate) message: String,
    pub(crate) os_error: Option<i32>,
}

impl Refusal {
    pub(crate) fn new(message: impl ToString) -> Self {
        Self {
            message: message.to_string(),
            os_error: None,
        }
    }
}

impl From<io::Error> for Refusal {
    fn from(e: io::Error) -> Self {
        Self {
            message: e.to_string(),
            os_error: e.raw_os_error(),
        }
    }
}

/// Everything that can fail in this crate. Each variant has a stable code, and variants that
/// come from the operating system carry its message.
///
/// ```
/// use syrp_process::{ChildProcess, Diagnostic, Streams};
/// let err = ChildProcess::start_command_line("", Streams::BOTH).unwrap_err();
/// assert_eq!(err.code().as_str(), "SYRP-PROCESS-0001");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProcessError {
    /// SYRP-PROCESS-0001: the argument list or command line names no program.
    NoProgram,
    /// SYRP-PROCESS-0002: a command line opens a double quote and never closes it.
    #[non_exhaustive]
    UnterminatedQuote {
        /// The byte offset of the opening quote in the command line.
        position: usize,
    },
    /// SYRP-PROCESS-0003: the child process could not be started.
    #[non_exhaustive]
    StartFailed {
        /// The program that was asked for.
        program: String,
        /// The operating system's message.
        message: String,
        /// The OS error code, when the OS reported one.
        os_error: Option<i32>,
    },
    /// SYRP-PROCESS-0004: reading the child's output failed part-way.
    #[non_exhaustive]
    OutputFailed {
        /// The operating system's message.
        message: String,
        /// The OS error code, when the OS reported one.
        os_error: Option<i32>,
    },
    /// SYRP-PROCESS-0005: the OS refused to kill the child process.
    #[non_exhaustive]
    KillFailed {
        /// The operating system's message.
        message: String,
        /// The OS error code, when the OS reported one.
        os_error: Option<i32>,
    },
    /// SYRP-PROCESS-0006: the operation is not available on this target.
    #[non_exhaustive]
    Unsupported {
        /// The operation that was attempted.
        operation: &'static str,
    },
    /// SYRP-PROCESS-0007: another holder kept an inter-process lock for the whole timeout.
    #[non_exhaustive]
    LockTimeout {
        /// The lock's name.
        name: String,
    },
    /// SYRP-PROCESS-0008: the OS object behind an inter-process lock could not be used.
    #[non_exhaustive]
    LockFailed {
        /// The lock's name.
        name: String,
        /// What went wrong, in the operating system's words where it reported something.
        message: String,
        /// The OS error code, when the OS reported one.
        os_error: Option<i32>,
    },
    /// SYRP-PROCESS-0009: a dynamic library could not be opened.
    #[non_exhaustive]
    LibraryNotOpened {
        /// The path or name that was asked for.
        library: String,
        /// The operating system's message.
        message: String,
        /// The OS error code, when the OS reported one (the Unix loader has only a message).
        os_error: Option<i32>,
    },
    /// SYRP-PROCESS-0010: a dynamic library does not export a symbol.
    #[non_exhaustive]
    SymbolNotFound {
        /// The symbol that was asked for.
        symbol: String,
        /// The operating system's message.
        message: String,
        /// The OS error code, when the OS reported one (the Unix loader has only a message).
        os_error: Option<i32>,
    },
    /// SYRP-PROCESS-0011: the OS refused to change this process's priority.
    #[non_exhaustive]
    PriorityRefused {
        /// The operating system's message.
        message: String,
        /// The OS error code, when the OS reported one.
        os_error: Option<i32>,
    },
    /// SYRP-PROCESS-0012: a document could not be handed to the application for it.
    #[non_exhaustive]
    DocumentNotOpened {
        /// The path or URL that was asked for.
        document: String,
        /// What went wrong, in the operating system's words where it reported something.
        message: String,
        /// The OS error code, when the OS reported one.
        os_error: Option<i32>,
    },
}

impl ProcessError {
    pub(crate) fn start_failed(program: &std::ffi::OsStr, e: &io::Error) -> Self {
        if e.kind() == io::ErrorKind::Unsupported {
            return Self::Unsupported {
                operation: "starting a process",
            };
        }
        Self::StartFailed {
            program: program.to_string_lossy().into_owned(),
            message: e.to_string(),
            os_error: e.raw_os_error(),
        }
    }

    /// The operating-system error code carried by this error, if any.
    ///
    /// ```
    /// use syrp_process::{ChildProcess, Streams};
    /// let err = ChildProcess::start(&["/no/such/program"], Streams::BOTH).unwrap_err();
    /// assert!(err.os_error().is_some());
    /// ```
    pub fn os_error(&self) -> Option<i32> {
        match self {
            Self::StartFailed { os_error, .. }
            | Self::OutputFailed { os_error, .. }
            | Self::KillFailed { os_error, .. }
            | Self::LockFailed { os_error, .. }
            | Self::LibraryNotOpened { os_error, .. }
            | Self::SymbolNotFound { os_error, .. }
            | Self::PriorityRefused { os_error, .. }
            | Self::DocumentNotOpened { os_error, .. } => *os_error,
            Self::NoProgram
            | Self::UnterminatedQuote { .. }
            | Self::Unsupported { .. }
            | Self::LockTimeout { .. } => None,
        }
    }
}

impl Diagnostic for ProcessError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::NoProgram => "SYRP-PROCESS-0001",
            Self::UnterminatedQuote { .. } => "SYRP-PROCESS-0002",
            Self::StartFailed { .. } => "SYRP-PROCESS-0003",
            Self::OutputFailed { .. } => "SYRP-PROCESS-0004",
            Self::KillFailed { .. } => "SYRP-PROCESS-0005",
            Self::Unsupported { .. } => "SYRP-PROCESS-0006",
            Self::LockTimeout { .. } => "SYRP-PROCESS-0007",
            Self::LockFailed { .. } => "SYRP-PROCESS-0008",
            Self::LibraryNotOpened { .. } => "SYRP-PROCESS-0009",
            Self::SymbolNotFound { .. } => "SYRP-PROCESS-0010",
            Self::PriorityRefused { .. } => "SYRP-PROCESS-0011",
            Self::DocumentNotOpened { .. } => "SYRP-PROCESS-0012",
        })
    }

    fn hint(&self) -> Option<Cow<'static, str>> {
        Some(match self {
            Self::NoProgram => "pass the program as the first argument".into(),
            Self::UnterminatedQuote { .. } => {
                "close the quote, or pass the arguments as a list to ChildProcess::start".into()
            }
            Self::StartFailed { .. } => {
                "check that the program exists, is executable and is on the PATH".into()
            }
            Self::OutputFailed { .. } => "the output read so far is still valid".into(),
            Self::KillFailed { .. } => "check that this process may signal the child".into(),
            Self::Unsupported { .. } => "build for Linux, macOS or Windows".into(),
            Self::LockTimeout { .. } => "retry later, or wait longer".into(),
            Self::LockFailed { .. } => "check the temporary folder and its permissions".into(),
            Self::LibraryNotOpened { .. } => {
                "check the path, the architecture and the library's own dependencies".into()
            }
            Self::SymbolNotFound { .. } => {
                "check the spelling, and that the library exports it without name mangling".into()
            }
            Self::PriorityRefused { .. } => {
                "carry on without it; raising the priority usually needs extra privileges".into()
            }
            Self::DocumentNotOpened { .. } => {
                "check that it exists, and that an application is set up to open it".into()
            }
        })
    }
}

impl fmt::Display for ProcessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        match self {
            Self::NoProgram => write!(f, "{code}: no program to start was given"),
            Self::UnterminatedQuote { position } => write!(
                f,
                "{code}: the double quote at byte {position} of the command line is never closed"
            ),
            Self::StartFailed {
                program, message, ..
            } => write!(f, "{code}: could not start {program:?}: {message}"),
            Self::OutputFailed { message, .. } => {
                write!(f, "{code}: reading the child's output failed: {message}")
            }
            Self::KillFailed { message, .. } => {
                write!(f, "{code}: could not kill the child process: {message}")
            }
            Self::Unsupported { operation } => {
                write!(f, "{code}: {operation} is not supported on this target")
            }
            Self::LockTimeout { name } => {
                write!(
                    f,
                    "{code}: timed out waiting for the inter-process lock {name:?}"
                )
            }
            Self::LockFailed { name, message, .. } => {
                write!(
                    f,
                    "{code}: the inter-process lock {name:?} failed: {message}"
                )
            }
            Self::LibraryNotOpened {
                library, message, ..
            } => write!(
                f,
                "{code}: could not open the library {library:?}: {message}"
            ),
            Self::SymbolNotFound {
                symbol, message, ..
            } => write!(f, "{code}: could not find the symbol {symbol:?}: {message}"),
            Self::PriorityRefused { message, .. } => {
                write!(f, "{code}: the process priority was not changed: {message}")
            }
            Self::DocumentNotOpened {
                document, message, ..
            } => write!(f, "{code}: could not open {document:?}: {message}"),
        }
    }
}

impl std::error::Error for ProcessError {}
