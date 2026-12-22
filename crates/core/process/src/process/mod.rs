// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Control of the current process.

use std::ffi::{OsStr, OsString};
use std::path::Path;

use crate::ProcessError;
use crate::error::Refusal;

#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos", windows)),
    path = "other.rs"
)]
mod os;

const SUPPORTED: bool = cfg!(any(target_os = "linux", target_os = "macos", windows));

/// How much of the processor a process gets compared with others.
///
/// ```
/// use syrp_process::ProcessPriority;
/// assert!(ProcessPriority::Low < ProcessPriority::Realtime);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum ProcessPriority {
    /// For work that should give way to everything else.
    #[doc(alias = "LowPriority")]
    Low,
    /// What processes usually start with.
    #[doc(alias = "NormalPriority")]
    Normal,
    /// Ahead of ordinary processes.
    #[doc(alias = "HighPriority")]
    High,
    /// The most that the OS offers a process. It can starve the rest of the system.
    #[doc(alias = "RealtimePriority")]
    Realtime,
}

/// The current process. This type has no values, only functions, all callable from any thread.
///
/// ```
/// use syrp_process::Process;
/// if Process::is_running_under_debugger() {
///     println!("timeouts are off");
/// }
/// ```
#[doc(alias = "juce::Process")]
#[derive(Debug)]
pub enum Process {}

impl Process {
    /// The exit code of a process that ended with [`terminate`](Self::terminate): 70, which
    /// BSD's `sysexits.h` calls an internal software error.
    ///
    /// ```
    /// assert_eq!(syrp_process::Process::TERMINATE_EXIT_CODE, 70);
    /// ```
    pub const TERMINATE_EXIT_CODE: u8 = 70;

    /// Asks the OS to give this whole process another priority.
    ///
    /// | Priority | Linux, macOS (nice value) | Windows (priority class) |
    /// |---|---|---|
    /// | `Low` | 10 | `BELOW_NORMAL` |
    /// | `Normal` | 0 | `NORMAL` |
    /// | `High` | -10 | `HIGH` |
    /// | `Realtime` | -20 | `REALTIME` |
    ///
    /// This is a request. When the OS refuses, the result is `SYRP-PROCESS-0011` and the
    /// program can carry on. Linux and macOS usually refuse unprivileged processes anything that
    /// raises the priority, including going back from `Low` to `Normal`. Windows quietly grants
    /// `HIGH` when it will not grant `REALTIME`; that is reported as a refusal, with `HIGH` in
    /// effect. Linux keeps this value per thread, so there it replaces the nice value of every
    /// thread that exists now, and later threads inherit it.
    ///
    /// Audio threads should use the realtime options of `syrp-thread` instead. A plugin should
    /// never change its host's priority. Other targets return `SYRP-PROCESS-0006`.
    ///
    /// ```no_run
    /// use syrp_process::{Process, ProcessPriority};
    /// if let Err(refusal) = Process::set_priority(ProcessPriority::High) {
    ///     eprintln!("{refusal}");
    /// }
    /// ```
    pub fn set_priority(priority: ProcessPriority) -> Result<(), ProcessError> {
        if !SUPPORTED {
            return Err(ProcessError::Unsupported {
                operation: "changing the process priority",
            });
        }
        os::set_priority(priority).map_err(|Refusal { message, os_error }| {
            ProcessError::PriorityRefused { message, os_error }
        })
    }

    /// Whether the user is working in this process right now, which is to say that the active
    /// window or application is this one.
    ///
    /// macOS updates the answer only while the main thread's run loop runs. Linux has no answer
    /// that does not depend on the window system, so there, and on other targets, this is
    /// always `true`.
    ///
    /// ```
    /// let show_floating_windows = syrp_process::Process::is_foreground_process();
    /// ```
    #[must_use]
    pub fn is_foreground_process() -> bool {
        os::is_foreground_process()
    }

    /// Asks the OS to make this process the one the user is working in, and returns whether it
    /// agreed. Current systems often refuse, so that programs cannot steal the focus.
    ///
    /// On macOS this activates the application. On Windows it brings the process's topmost
    /// visible main window to the front, so it needs to have one. On Linux and other targets it
    /// does nothing and returns `false`.
    ///
    /// ```no_run
    /// syrp_process::Process::make_foreground_process();
    /// ```
    pub fn make_foreground_process() -> bool {
        os::make_foreground_process()
    }

    /// Whether a debugger is attached to this process. On Linux anything that traces the
    /// process counts, such as `strace`. Always `false` on other targets than Linux, macOS and
    /// Windows, and when the OS will not say.
    ///
    /// ```
    /// let patient = syrp_process::Process::is_running_under_debugger();
    /// ```
    #[must_use]
    pub fn is_running_under_debugger() -> bool {
        os::is_running_under_debugger()
    }

    /// Ends this process at once with [`TERMINATE_EXIT_CODE`](Self::TERMINATE_EXIT_CODE).
    ///
    /// This is for emergencies. Nothing is cleaned up: no destructors or exit handlers run, and
    /// output that is still buffered is lost. A plugin that calls it takes its host down.
    ///
    /// ```no_run
    /// syrp_process::Process::terminate();
    /// ```
    pub fn terminate() -> ! {
        os::terminate(Self::TERMINATE_EXIT_CODE)
    }

    /// Opens a file, folder or URL in the application that the user has chosen for it.
    ///
    /// Text that starts with a scheme of two or more characters and a colon, such as
    /// `https://example.com` or `mailto:a@example.com`, is a URL. Anything else is a path (so
    /// `C:\a.txt` is one), and it must exist; relative paths start at the working directory.
    ///
    /// | Platform | Opened with | `parameters` |
    /// |---|---|---|
    /// | Linux | `xdg-open` | Ignored: `xdg-open` has no way to pass them on |
    /// | macOS | `open` | Split like a [command line](crate::ChildProcess::start_command_line) and given to the application if this starts it |
    /// | Windows | `ShellExecuteW` | Given to the program if `path_or_url` is one |
    ///
    /// Fails with `SYRP-PROCESS-0012` when the path does not exist or the OS reports a failure.
    /// `Ok` means that the OS took the request; the application may still fail to show the
    /// document. On Linux and macOS this waits up to two seconds for the OS's answer. Other
    /// targets return `SYRP-PROCESS-0006`.
    ///
    /// Do not pass on untrusted text: opening a program runs it.
    ///
    /// ```
    /// use syrp_process::{Diagnostic, Process};
    /// let err = Process::open_document("/no/such/manual.pdf", "").unwrap_err();
    /// assert_eq!(err.code().as_str(), "SYRP-PROCESS-0012");
    /// ```
    pub fn open_document(
        path_or_url: impl AsRef<OsStr>,
        parameters: &str,
    ) -> Result<(), ProcessError> {
        if !SUPPORTED {
            return Err(ProcessError::Unsupported {
                operation: "opening a document",
            });
        }
        let document = path_or_url.as_ref();
        // Splitting first keeps a bad command line the same error on every platform.
        let split = crate::command_line::split(parameters)?;
        resolve(document)
            .and_then(|target| os::open_document(&target, parameters, &split))
            .map_err(
                |Refusal { message, os_error }| ProcessError::DocumentNotOpened {
                    document: document.to_string_lossy().into_owned(),
                    message,
                    os_error,
                },
            )
    }
}

/// Passes URLs through, and makes paths absolute after checking that they exist. An absolute
/// path also cannot be taken for an option by the program that opens it.
fn resolve(document: &OsStr) -> Result<OsString, Refusal> {
    if document.is_empty() {
        return Err(Refusal::new("the name is empty"));
    }
    if is_url(document) {
        return Ok(document.to_owned());
    }
    Path::new(document).metadata()?;
    Ok(std::path::absolute(document)?.into_os_string())
}

/// Whether `document` starts with a URL scheme (RFC 3986) that is longer than a drive letter.
fn is_url(document: &OsStr) -> bool {
    let text = document.to_string_lossy();
    text.split_once(':').is_some_and(|(scheme, _)| {
        scheme.len() > 1
            && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    })
}

/// Runs the desktop's own opener, which normally hands over the document and exits.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn run_opener(args: &[&OsStr]) -> Result<(), Refusal> {
    use crate::{ChildProcess, Streams};
    let opener = args[0].to_string_lossy();
    let child = ChildProcess::start(args, Streams::NONE).map_err(|e| Refusal {
        message: e.to_string(),
        os_error: e.os_error(),
    })?;
    // Some desktops keep it running for as long as the application, which is a success.
    child.wait_for_process_to_finish(Some(std::time::Duration::from_secs(2)));
    match child.exit_code() {
        None | Some(0) => Ok(()),
        Some(code) => Err(Refusal::new(format!(
            "{opener} failed with exit code {code}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b4_urls_are_told_from_paths() {
        for url in [
            "https://a.b/c",
            "mailto:x@y.z",
            "file:///tmp",
            "x-my.app+1:go",
        ] {
            assert!(is_url(url.as_ref()), "{url}");
        }
        for path in [
            "C:\\a.txt",
            "c:/a",
            "/a:b",
            "./ab:c",
            "a b:c",
            "1a:b",
            ":a",
            "",
            "www.a.b",
        ] {
            assert!(!is_url(path.as_ref()), "{path}");
        }
    }

    #[test]
    fn b4_existing_paths_become_absolute_and_urls_stay() {
        // Cargo runs tests in the package's folder.
        let expected = std::env::current_dir().unwrap().join("Cargo.toml");
        assert_eq!(resolve("Cargo.toml".as_ref()).ok(), Some(expected.into()));
        assert!(resolve("-no-such-file".as_ref()).is_err());
        let url = OsStr::new("https://example.com");
        assert_eq!(resolve(url).ok().as_deref(), Some(url));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn b4_an_opener_that_is_missing_or_fails_is_reported() {
        let missing = run_opener(&["/no/such/opener".as_ref()]).unwrap_err();
        assert!(missing.os_error.is_some());
        // This binary stands in for an opener. It rejects an option it does not know.
        let exe = std::env::current_exe().unwrap();
        let failed = run_opener(&[exe.as_ref(), "--no-such-option".as_ref()]).unwrap_err();
        assert!(failed.message.contains("exit code"), "{}", failed.message);
        let fine = run_opener(&[exe.as_ref(), "--list".as_ref()]);
        assert!(fine.is_ok());
    }
}
