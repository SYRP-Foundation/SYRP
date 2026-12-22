// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Child processes with captured output.

use std::ffi::OsStr;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use std::{fmt, io};

use crate::output::Output;
use crate::{ProcessError, command_line};

/// The longest pause between two looks at whether the child has finished.
const MAX_POLL: Duration = Duration::from_millis(10);

/// Which of a child's output streams to capture. A stream that is not captured is discarded.
///
/// ```
/// use syrp_process::Streams;
/// assert_eq!(Streams::BOTH, Streams { stdout: true, stderr: true });
/// assert_eq!(Streams::default(), Streams::BOTH);
/// ```
#[doc(alias = "StreamFlags")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Streams {
    /// Capture standard output.
    #[doc(alias = "wantStdOut")]
    pub stdout: bool,
    /// Capture standard error.
    #[doc(alias = "wantStdErr")]
    pub stderr: bool,
}

impl Streams {
    /// Capture both streams, interleaved in the order the child wrote them.
    ///
    /// ```
    /// assert!(syrp_process::Streams::BOTH.stderr);
    /// ```
    pub const BOTH: Self = Self {
        stdout: true,
        stderr: true,
    };
    /// Capture neither stream.
    ///
    /// ```
    /// assert!(!syrp_process::Streams::NONE.stdout);
    /// ```
    pub const NONE: Self = Self {
        stdout: false,
        stderr: false,
    };
}

impl Default for Streams {
    fn default() -> Self {
        Self::BOTH
    }
}

enum State {
    Running(Child),
    /// The exit code, or `None` when the OS would not tell.
    Finished(Option<u32>),
}

/// A launched program, its output and its exit code.
///
/// A background thread collects the captured output from the start, so a child that writes a
/// lot never stalls on a full pipe, even while its owner only waits for it. Output that is not
/// read stays in memory until the `ChildProcess` is dropped.
///
/// **Dropping a `ChildProcess` does not end the child.** The child keeps running; for as long
/// as this process lives, what the child still writes is discarded. Call [`kill`](Self::kill)
/// first to end it.
///
/// The child's standard input is empty. It inherits this process's environment and working
/// directory. Every method takes `&self` and may be called from any thread.
///
/// ```no_run
/// use std::time::Duration;
/// use syrp_process::{ChildProcess, Streams};
/// let child = ChildProcess::start(&["plugin-scanner", "/path/to/plugin"], Streams::BOTH)?;
/// if !child.wait_for_process_to_finish(Some(Duration::from_secs(30))) {
///     child.kill()?;
/// }
/// println!("{:?}: {}", child.exit_code(), child.read_all_process_output()?);
/// # Ok::<(), syrp_process::ProcessError>(())
/// ```
#[doc(alias = "juce::ChildProcess")]
pub struct ChildProcess {
    state: Mutex<State>,
    output: Arc<Output>,
}

impl ChildProcess {
    /// Starts the program named by the first of `args`, passing it the rest as arguments,
    /// exactly as they are given. No shell is involved.
    ///
    /// A program name without a path is looked up by the OS's rules (the `PATH` on Unix).
    /// Fails with `SYRP-PROCESS-0001` when `args` is empty or its first item is, and with
    /// `SYRP-PROCESS-0003` when the OS cannot start the program.
    ///
    /// ```
    /// use syrp_process::{ChildProcess, Diagnostic, Streams};
    /// let err = ChildProcess::start(&["/no/such/program"], Streams::BOTH).unwrap_err();
    /// assert_eq!(err.code().as_str(), "SYRP-PROCESS-0003");
    /// ```
    pub fn start(args: &[impl AsRef<OsStr>], streams: Streams) -> Result<Self, ProcessError> {
        let (program, rest) = match args.split_first() {
            Some((program, rest)) if !program.as_ref().is_empty() => (program.as_ref(), rest),
            _ => return Err(ProcessError::NoProgram),
        };
        let mut command = Command::new(program);
        command.args(rest).stdin(Stdio::null());
        let output =
            capture(&mut command, streams).map_err(|e| ProcessError::start_failed(program, &e))?;
        let child = command
            .spawn()
            .map_err(|e| ProcessError::start_failed(program, &e))?;
        // `command` still holds this process's copies of the pipe's write end. They close as
        // it goes out of scope here; otherwise the output would never end.
        Ok(Self {
            state: Mutex::new(State::Running(child)),
            output,
        })
    }

    /// Splits `command` into arguments and [`start`](Self::start)s them.
    ///
    /// The splitting rules are Syrp's own and the same on every platform:
    ///
    /// 1. Arguments are separated by one or more space characters (U+0020). Spaces at either
    ///    end are ignored. Tabs and newlines are ordinary characters.
    /// 2. A double quote starts a quoted section, which runs to the next double quote. Spaces
    ///    inside it are kept. The quotes themselves are removed.
    /// 3. A quoted section joins whatever touches it: `a"b c"d` is the one argument `ab cd`,
    ///    and `""` on its own is an empty argument.
    /// 4. Nothing else is special. Backslashes (so Windows paths work as they are), single
    ///    quotes, `$` and `*` are ordinary characters. An argument that must contain a double
    ///    quote needs [`start`](Self::start).
    /// 5. A quote that is never closed is an error, `SYRP-PROCESS-0002`.
    ///
    /// ```no_run
    /// use syrp_process::{ChildProcess, Streams};
    /// let child = ChildProcess::start_command_line(
    ///     r#""C:\Program Files\Tool\tool.exe" --in "my file.wav""#,
    ///     Streams { stdout: true, stderr: false },
    /// )?;
    /// # Ok::<(), syrp_process::ProcessError>(())
    /// ```
    pub fn start_command_line(command: &str, streams: Streams) -> Result<Self, ProcessError> {
        Self::start(&command_line::split(command)?, streams)
    }

    /// Whether the child is still running.
    ///
    /// ```no_run
    /// # use syrp_process::{ChildProcess, Streams};
    /// let child = ChildProcess::start(&["sleep", "1"], Streams::NONE)?;
    /// assert!(child.is_running());
    /// # Ok::<(), syrp_process::ProcessError>(())
    /// ```
    #[must_use]
    pub fn is_running(&self) -> bool {
        matches!(*self.poll(), State::Running(_))
    }

    /// Reads captured output into `dest` and returns how many bytes it wrote there. When both
    /// streams are captured they arrive interleaved, in the order the child wrote them.
    ///
    /// Blocks until at least one byte is available. `Ok(0)` means the output has ended (or
    /// `dest` is empty). The output ends when the child, and any process that inherited its
    /// streams, has closed them.
    ///
    /// ```no_run
    /// # use syrp_process::{ChildProcess, Streams};
    /// let child = ChildProcess::start(&["ls"], Streams::BOTH)?;
    /// let mut buffer = [0; 1024];
    /// loop {
    ///     match child.read_process_output(&mut buffer)? {
    ///         0 => break,
    ///         n => println!("{:?}", &buffer[..n]),
    ///     }
    /// }
    /// # Ok::<(), syrp_process::ProcessError>(())
    /// ```
    pub fn read_process_output(&self, dest: &mut [u8]) -> Result<usize, ProcessError> {
        self.output.read(dest)
    }

    /// Blocks until the output has ended and the child has finished, then returns all output
    /// that has not been read yet. Bytes that are not UTF-8 become U+FFFD.
    ///
    /// A process that the child started and that inherited its streams keeps the output open,
    /// so this waits for that process as well.
    ///
    /// ```no_run
    /// # use syrp_process::{ChildProcess, Streams};
    /// let child = ChildProcess::start(&["rustc", "--version"], Streams::BOTH)?;
    /// assert!(child.read_all_process_output()?.starts_with("rustc "));
    /// # Ok::<(), syrp_process::ProcessError>(())
    /// ```
    pub fn read_all_process_output(&self) -> Result<String, ProcessError> {
        let bytes = self.output.read_to_end()?;
        self.wait_for_process_to_finish(None);
        Ok(String::from_utf8(bytes)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
    }

    /// Blocks until the child has finished or `timeout` has passed (`None` waits as long as it
    /// takes). Returns whether the child has finished. Zero looks once without waiting.
    ///
    /// ```no_run
    /// # use std::time::Duration;
    /// # use syrp_process::{ChildProcess, Streams};
    /// let child = ChildProcess::start(&["sleep", "60"], Streams::NONE)?;
    /// assert!(!child.wait_for_process_to_finish(Some(Duration::from_millis(10))));
    /// # Ok::<(), syrp_process::ProcessError>(())
    /// ```
    pub fn wait_for_process_to_finish(&self, timeout: Option<Duration>) -> bool {
        // An unrepresentable deadline is as good as none.
        let deadline = timeout.and_then(|t| Instant::now().checked_add(t));
        let mut pause = Duration::from_millis(1);
        // Polling keeps the state unlocked between looks, so another thread can kill the child
        // or ask about it during the wait.
        while self.is_running() {
            let left = deadline.map(|d| d.saturating_duration_since(Instant::now()));
            if left == Some(Duration::ZERO) {
                return false;
            }
            std::thread::sleep(left.map_or(pause, |l| l.min(pause)));
            pause = (pause * 2).min(MAX_POLL);
        }
        true
    }

    /// The child's exit code, or `None` while it is running.
    ///
    /// On Unix a child that was ended by signal `n` reports `128 + n`, as shells do, so
    /// [`kill`](Self::kill) gives 137. On Windows a killed child reports 1. `None` after the
    /// child has finished means that the OS could not say: on Unix that happens when this
    /// process ignores `SIGCHLD` or something else has already collected the child.
    ///
    /// ```no_run
    /// # use syrp_process::{ChildProcess, Streams};
    /// let child = ChildProcess::start(&["false"], Streams::NONE)?;
    /// child.wait_for_process_to_finish(None);
    /// assert_eq!(child.exit_code(), Some(1));
    /// # Ok::<(), syrp_process::ProcessError>(())
    /// ```
    #[doc(alias = "getExitCode")]
    #[must_use]
    pub fn exit_code(&self) -> Option<u32> {
        match *self.poll() {
            State::Running(_) => None,
            State::Finished(code) => code,
        }
    }

    /// Ends the child at once, without giving it a chance to clean up. Does nothing if it has
    /// already finished. Processes that the child started are not affected.
    ///
    /// The child may take a moment to disappear; follow with
    /// [`wait_for_process_to_finish`](Self::wait_for_process_to_finish) if that matters. Output
    /// from before the kill can still be read.
    ///
    /// ```no_run
    /// # use syrp_process::{ChildProcess, Streams};
    /// let child = ChildProcess::start(&["sleep", "60"], Streams::NONE)?;
    /// child.kill()?;
    /// assert!(child.wait_for_process_to_finish(None));
    /// # Ok::<(), syrp_process::ProcessError>(())
    /// ```
    pub fn kill(&self) -> Result<(), ProcessError> {
        match &mut *self.poll() {
            State::Finished(_) => Ok(()),
            State::Running(child) => child.kill().map_err(|e| ProcessError::KillFailed {
                message: e.to_string(),
                os_error: e.raw_os_error(),
            }),
        }
    }

    /// Locks the state after bringing it up to date with the OS.
    fn poll(&self) -> MutexGuard<'_, State> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let State::Running(child) = &mut *state {
            match child.try_wait() {
                Ok(None) => {}
                Ok(Some(status)) => *state = State::Finished(Some(code_of(status))),
                // The OS no longer knows this child, so it is not running.
                Err(_) => *state = State::Finished(None),
            }
        }
        state
    }
}

impl fmt::Debug for ChildProcess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = f.debug_struct("ChildProcess");
        match &*self.poll() {
            State::Running(child) => s.field("running", &child.id()),
            State::Finished(code) => s.field("finished", code),
        };
        s.finish_non_exhaustive()
    }
}

impl Drop for ChildProcess {
    fn drop(&mut self) {
        self.output.abandon();
        // On Unix a finished child stays in the process table until its parent collects it, so
        // someone has to wait for a child that outlives its owner here.
        #[cfg(unix)]
        {
            let state = std::mem::replace(&mut *self.poll(), State::Finished(None));
            if let State::Running(mut child) = state {
                // If no thread can be started, the only cost is that table entry.
                let _ = syrp_thread::Thread::launch(move || {
                    let _ = child.wait();
                });
            }
        }
    }
}

/// Points the chosen streams of `command` at one shared pipe, which keeps their writes in
/// order, and starts draining it.
fn capture(command: &mut Command, streams: Streams) -> io::Result<Arc<Output>> {
    command.stdout(Stdio::null()).stderr(Stdio::null());
    if streams == Streams::NONE {
        return Ok(Arc::new(Output::ended()));
    }
    let (reader, writer) = io::pipe()?;
    if streams.stdout {
        command.stdout(writer.try_clone()?);
    }
    if streams.stderr {
        command.stderr(writer);
    }
    Output::drain(reader).map_err(io::Error::other)
}

#[cfg(unix)]
fn code_of(status: ExitStatus) -> u32 {
    use std::os::unix::process::ExitStatusExt;
    let code = status
        .code()
        .or_else(|| status.signal().map(|signal| 128 + signal));
    // A status from `try_wait` is always one or the other.
    code.unwrap_or(-1).cast_unsigned()
}

#[cfg(not(unix))]
fn code_of(status: ExitStatus) -> u32 {
    status.code().unwrap_or(-1).cast_unsigned()
}
