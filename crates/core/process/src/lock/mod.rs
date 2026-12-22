// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Named locks between processes.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::ProcessError;
use crate::error::Refusal;

#[cfg_attr(any(target_os = "linux", target_os = "macos"), path = "unix.rs")]
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos", windows)),
    path = "other.rs"
)]
mod os;

/// The longest name, in bytes, that `os_name` keeps whole.
const MAX_NAME: usize = 160;

struct State {
    /// The OS lock, while any guard lives.
    held: Option<os::Held>,
    guards: usize,
    /// A thread is waiting for the OS lock, with this state unlocked.
    acquiring: bool,
}

/// A lock that processes find by name and exclude each other with.
///
/// All locks with the same name, in any process of the same user (and on Windows, the same login
/// session), are one lock. The OS releases it when the process that holds it ends, however it
/// ends.
///
/// The lock is re-entrant within one `InterProcessLock`: while a guard is alive, further
/// [`lock`](Self::lock) calls on the same object succeed at once, **from any thread**, and the
/// lock is released when the last guard is dropped. It therefore does not keep the threads that
/// share one object apart; use a [`std::sync::Mutex`] for that. Two separate objects with the
/// same name do exclude each other, even within one process or thread.
///
/// # Names
/// Any text is a valid name, and names that differ in any way are different locks. In the OS's
/// own namespace, ASCII lower-case letters, digits, `-`, `_` and `.` stand for themselves, and
/// every other byte of the UTF-8 name becomes `%` and two hexadecimal digits. If the result is
/// longer than 160 bytes, it is cut there and `~` and a 64-bit hash of the whole name follow.
///
/// | Platform | OS object |
/// |---|---|
/// | Linux, macOS | An advisory `flock` on `syrp-locks-<user id>/<name>.lock` in the temporary folder. The folder is private to the user, and the files stay behind. Processes with different `TMPDIR`s do not see each other's locks. |
/// | Windows | The named mutex `Local\syrp-lock-<name>` |
/// | Others | None: `lock` returns `SYRP-PROCESS-0006` |
///
/// ```
/// use std::time::Duration;
/// use syrp_process::InterProcessLock;
/// let lock = InterProcessLock::new("com.example.my-app.settings");
/// {
///     let _guard = lock.lock(Some(Duration::from_secs(5)))?;
///     // Only one process at a time gets here.
/// }
/// # Ok::<(), syrp_process::ProcessError>(())
/// ```
#[doc(alias = "juce::InterProcessLock")]
pub struct InterProcessLock {
    name: String,
    state: Mutex<State>,
    changed: Condvar,
}

impl InterProcessLock {
    /// Makes a lock called `name` without locking it or touching the OS.
    ///
    /// ```
    /// let lock = syrp_process::InterProcessLock::new("my-app");
    /// assert_eq!(lock.name(), "my-app");
    /// ```
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            state: Mutex::new(State {
                held: None,
                guards: 0,
                acquiring: false,
            }),
            changed: Condvar::new(),
        }
    }

    /// The name given to [`new`](Self::new).
    ///
    /// ```
    /// assert_eq!(syrp_process::InterProcessLock::new("a b").name(), "a b");
    /// ```
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Locks, waiting up to `timeout` for the current holder. `None` waits as long as it takes,
    /// and zero tries once.
    ///
    /// Fails with `SYRP-PROCESS-0007` when the time is up, and with `SYRP-PROCESS-0008` when the
    /// OS object cannot be used. A holder that died without unlocking counts as having unlocked,
    /// so whatever the lock protects may have been left half-written.
    ///
    /// ```
    /// use std::time::Duration;
    /// use syrp_process::{Diagnostic, InterProcessLock};
    /// let (a, b) = (InterProcessLock::new("doc-lock"), InterProcessLock::new("doc-lock"));
    /// let guard = a.lock(None)?;
    /// let again = a.lock(None)?; // re-entrant
    /// let err = b.lock(Some(Duration::ZERO)).unwrap_err();
    /// assert_eq!(err.code().as_str(), "SYRP-PROCESS-0007");
    /// # Ok::<(), syrp_process::ProcessError>(())
    /// ```
    #[doc(alias = "enter")]
    pub fn lock(
        &self,
        timeout: Option<Duration>,
    ) -> Result<InterProcessLockGuard<'_>, ProcessError> {
        if cfg!(not(any(target_os = "linux", target_os = "macos", windows))) {
            return Err(ProcessError::Unsupported {
                operation: "locking between processes",
            });
        }
        // An unrepresentable deadline is as good as none.
        let deadline = timeout.and_then(|t| Instant::now().checked_add(t));
        let mut state = self.state();
        while state.held.is_none() && state.acquiring {
            // Another thread is already asking the OS on behalf of this object.
            state = match deadline {
                None => self
                    .changed
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner),
                Some(deadline) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(self.timed_out());
                    }
                    let waited = self.changed.wait_timeout(state, left);
                    waited.unwrap_or_else(PoisonError::into_inner).0
                }
            };
        }
        if state.held.is_none() {
            state.acquiring = true;
            drop(state);
            let acquired = os::acquire(&os_name(&self.name), deadline);
            state = self.state();
            state.acquiring = false;
            self.changed.notify_all();
            state.held = match acquired {
                Ok(Some(held)) => Some(held),
                Ok(None) => return Err(self.timed_out()),
                Err(Refusal { message, os_error }) => {
                    return Err(ProcessError::LockFailed {
                        name: self.name.clone(),
                        message,
                        os_error,
                    });
                }
            };
        }
        state.guards += 1;
        Ok(InterProcessLockGuard { lock: self })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn timed_out(&self) -> ProcessError {
        ProcessError::LockTimeout {
            name: self.name.clone(),
        }
    }
}

impl std::fmt::Debug for InterProcessLock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InterProcessLock")
            .field("name", &self.name)
            .field("guards", &self.state().guards)
            .finish_non_exhaustive()
    }
}

/// Keeps an [`InterProcessLock`] locked. Dropping the last guard unlocks it.
///
/// ```
/// use syrp_process::{InterProcessLock, InterProcessLockGuard};
/// let lock = InterProcessLock::new("doc-guard");
/// let guard: InterProcessLockGuard<'_> = lock.lock(None)?;
/// drop(guard);
/// # Ok::<(), syrp_process::ProcessError>(())
/// ```
#[doc(alias = "ScopedLockType")]
#[derive(Debug)]
#[must_use = "the lock is released as soon as the guard is dropped"]
pub struct InterProcessLockGuard<'a> {
    lock: &'a InterProcessLock,
}

impl Drop for InterProcessLockGuard<'_> {
    fn drop(&mut self) {
        let mut state = self.lock.state();
        state.guards -= 1;
        if state.guards == 0 {
            state.held = None;
        }
    }
}

/// Turns a lock name into one that is legal for a file and for a Windows kernel object.
///
/// Upper-case letters are escaped because macOS file names usually ignore case. `~` marks a
/// shortened name, and is never produced otherwise.
fn os_name(name: &str) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for byte in name.bytes() {
        match byte {
            b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => out.push(char::from(byte)),
            // Writing to a `String` cannot fail.
            _ => _ = write!(out, "%{byte:02x}"),
        }
    }
    if out.len() > MAX_NAME {
        // FNV-1a, 64 bits. It only has to be the same in every process.
        let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
        out.truncate(MAX_NAME);
        _ = write!(out, "~{hash:016x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b2_names_are_sanitised_to_legal_distinct_names() {
        for (name, expected) in [
            ("", ""),
            ("my-app_1.2", "my-app_1.2"),
            ("App", "%41pp"),
            ("a/b\\c:d", "a%2fb%5cc%3ad"),
            ("../x y%", "..%2fx%20y%25"),
            ("é\0~", "%c3%a9%00%7e"),
        ] {
            assert_eq!(os_name(name), expected, "{name:?}");
        }
    }

    #[test]
    fn b2_long_names_are_shortened_but_stay_distinct() {
        let exact = "x".repeat(MAX_NAME);
        assert_eq!(os_name(&exact), exact);
        let (a, b) = (os_name(&format!("{exact}a")), os_name(&format!("{exact}b")));
        assert_eq!(a.len(), MAX_NAME + 17);
        assert!(a.starts_with(&format!("{exact}~")));
        assert_ne!(a, b);
        assert!(os_name(&"é".repeat(100)).is_ascii());
    }
}
