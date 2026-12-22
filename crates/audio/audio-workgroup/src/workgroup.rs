// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`AudioWorkgroup`] and the token that keeps a thread in one.

use std::fmt;
use std::marker::PhantomData;

use crate::{WorkgroupError, os};

/// A handle to an OS audio workgroup: threads that work together towards one deadline, which
/// the scheduler then treats as a unit.
///
/// Handles are cheap to clone and compare equal when they name the same OS object. An empty
/// handle ([`Default`]) names none. Only macOS 11, iOS 14 and later have workgroups, so on any
/// other system every handle is empty.
///
/// Cloning never allocates. Dropping the last handle to an object may free it inside the OS,
/// so keep one alive off the audio thread.
///
/// ```
/// use syrp_audio_workgroup::AudioWorkgroup;
/// let none = AudioWorkgroup::default();
/// assert!(!none.is_valid());
/// assert_eq!(none, none.clone());
/// ```
#[doc(alias = "juce::AudioWorkgroup")]
#[derive(Clone, Default, PartialEq, Eq)]
pub struct AudioWorkgroup {
    raw: Option<os::RawWorkgroup>,
}

impl AudioWorkgroup {
    /// Wraps an `os_workgroup_t`, retaining it; dropping the handle releases it. A null
    /// pointer, or a system older than macOS 11, gives an empty workgroup.
    ///
    /// Audio backends read the pointer from the device's IO-thread workgroup property, and
    /// plugin wrappers get it from the host. The caller keeps its own reference.
    ///
    /// # Safety
    /// `workgroup` must be null, or point to a live `os_workgroup` object for the whole call.
    ///
    /// ```
    /// use syrp_audio_workgroup::AudioWorkgroup;
    /// // SAFETY: null is allowed and names no workgroup.
    /// let none = unsafe { AudioWorkgroup::from_raw(std::ptr::null_mut()) };
    /// assert!(!none.is_valid());
    /// ```
    #[cfg(target_vendor = "apple")]
    #[must_use]
    pub unsafe fn from_raw(workgroup: *mut std::ffi::c_void) -> Self {
        Self {
            // SAFETY: forwarded from our caller, who upholds the same contract.
            raw: unsafe { os::RawWorkgroup::retain(workgroup) },
        }
    }

    /// Whether this handle names a workgroup.
    ///
    /// ```
    /// # use syrp_audio_workgroup::AudioWorkgroup;
    /// assert!(!AudioWorkgroup::default().is_valid());
    /// ```
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.raw.is_some()
    }

    /// How many threads the OS recommends joining to this workgroup. The figure comes from the
    /// hardware and the workgroup's attributes, not from the current load, so fewer threads may
    /// do better on a busy system.
    ///
    /// Returns 0, meaning "no recommendation", for an empty workgroup and when the OS gives
    /// none.
    ///
    /// ```
    /// # use syrp_audio_workgroup::AudioWorkgroup;
    /// let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    /// let workers = match AudioWorkgroup::default().max_parallel_threads() {
    ///     0 => cores,
    ///     n => n.min(cores),
    /// };
    /// assert!(workers >= 1);
    /// ```
    #[doc(alias = "getMaxParallelThreadCount")]
    #[must_use]
    pub fn max_parallel_threads(&self) -> usize {
        self.raw
            .as_ref()
            .map_or(0, os::RawWorkgroup::max_parallel_threads)
    }

    /// Joins the calling thread to this workgroup until the returned token drops.
    ///
    /// Joining an empty workgroup succeeds with an unattached token. The OS allows a thread one
    /// workgroup at a time: a thread that already belongs to one gets `SYRP-THREAD-0100` and
    /// keeps its membership. A cancelled workgroup gives `SYRP-THREAD-0101`, any other refusal
    /// `SYRP-THREAD-0102`.
    ///
    /// Not RT-safe: call it as the thread starts or while it idles.
    ///
    /// ```
    /// # use syrp_audio_workgroup::AudioWorkgroup;
    /// let token = AudioWorkgroup::default().join()?;
    /// assert!(!token.is_attached()); // nothing to join, and nothing to leave
    /// # Ok::<(), syrp_audio_workgroup::WorkgroupError>(())
    /// ```
    pub fn join(&self) -> Result<WorkgroupToken, WorkgroupError> {
        let raw = self.raw.as_ref();
        let joined = raw.map(os::RawWorkgroup::join).transpose()?;
        Ok(WorkgroupToken {
            joined,
            _this_thread: PhantomData,
        })
    }
}

impl fmt::Debug for AudioWorkgroup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.raw {
            Some(raw) => write!(f, "AudioWorkgroup({:p})", raw.as_ptr()),
            None => f.write_str("AudioWorkgroup(empty)"),
        }
    }
}

/// Keeps the calling thread in an [`AudioWorkgroup`]; dropping it leaves.
///
/// A token cannot move to another thread, because only the thread that joined may leave. Drop
/// it before the thread ends: the OS aborts the process if a thread exits while still joined,
/// so never leak a token with [`std::mem::forget`].
///
/// ```compile_fail,E0277
/// let token = syrp_audio_workgroup::AudioWorkgroup::default().join().unwrap();
/// std::thread::spawn(move || drop(token)); // tokens are not `Send`
/// ```
#[doc(alias = "juce::WorkgroupToken")]
#[must_use = "dropping the token leaves the workgroup"]
pub struct WorkgroupToken {
    /// Leaves on drop.
    joined: Option<os::RawToken>,
    /// Makes the token neither `Send` nor `Sync`.
    _this_thread: PhantomData<*const ()>,
}

impl WorkgroupToken {
    /// Whether the token holds the thread in a workgroup. It is `false` only for a token made
    /// by joining an empty workgroup.
    ///
    /// ```
    /// # use syrp_audio_workgroup::AudioWorkgroup;
    /// assert!(!AudioWorkgroup::default().join().unwrap().is_attached());
    /// ```
    #[doc(alias = "getTokenProvider")]
    #[must_use]
    pub fn is_attached(&self) -> bool {
        self.joined.is_some()
    }

    /// Leaves the workgroup now. The same as dropping the token.
    ///
    /// ```
    /// # use syrp_audio_workgroup::AudioWorkgroup;
    /// AudioWorkgroup::default().join().unwrap().leave();
    /// ```
    #[doc(alias = "reset")]
    pub fn leave(self) {
        drop(self);
    }
}

impl fmt::Debug for WorkgroupToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkgroupToken")
            .field("attached", &self.is_attached())
            .finish()
    }
}
