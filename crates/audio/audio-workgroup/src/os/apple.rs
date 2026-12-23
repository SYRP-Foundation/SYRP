// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! macOS and iOS: `os_workgroup` and the Mach time-constraint policy.
//!
//! The workgroup functions arrived in macOS 11 and iOS 14, later than Rust's oldest supported
//! system, so they are looked up at run time; linking them would stop the program from
//! starting on an older one.

use std::ffi::{CStr, c_int, c_void};
use std::ptr::NonNull;
use std::sync::OnceLock;

use syrp_thread::{RealtimeOptions, ThreadError};

use crate::{Refusal, SchedulingGrant, WorkgroupError};

/// Room for an `os_workgroup_join_token_s`, whose documented contents are opaque: 40 bytes in
/// the current 64-bit SDK, with no pointer-sized alignment. Kept larger and stricter.
#[repr(C, align(16))]
struct JoinToken([u8; 64]);

/// The `os_workgroup` and `os_object` functions, with their C signatures.
struct Api {
    retain: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    release: unsafe extern "C" fn(*mut c_void),
    join: unsafe extern "C" fn(*mut c_void, *mut JoinToken) -> c_int,
    leave: unsafe extern "C" fn(*mut c_void, *mut JoinToken),
    max_parallel_threads: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int,
    test_cancel: unsafe extern "C" fn(*mut c_void) -> bool,
}

/// The functions, or `None` on a system without workgroups.
fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| {
        let find = |name: &CStr| {
            // SAFETY: RTLD_DEFAULT searches the loaded images and `name` is NUL-terminated.
            NonNull::new(unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) })
        };
        let retain = find(c"os_retain")?;
        let release = find(c"os_release")?;
        let join = find(c"os_workgroup_join")?;
        let leave = find(c"os_workgroup_leave")?;
        let max_parallel_threads = find(c"os_workgroup_max_parallel_threads")?;
        let test_cancel = find(c"os_workgroup_testcancel")?;
        // SAFETY: each symbol is the system's function of that name, whose C prototype in
        // <os/object.h> or <os/workgroup_object.h> is the field's type; data and function
        // pointers have the same size and representation on Apple targets.
        unsafe {
            use std::mem::transmute as cast;
            type P = NonNull<c_void>;
            Some(Api {
                retain: cast::<P, unsafe extern "C" fn(*mut c_void) -> *mut c_void>(retain),
                release: cast::<P, unsafe extern "C" fn(*mut c_void)>(release),
                join: cast::<P, unsafe extern "C" fn(*mut c_void, *mut JoinToken) -> c_int>(join),
                leave: cast::<P, unsafe extern "C" fn(*mut c_void, *mut JoinToken)>(leave),
                max_parallel_threads: cast::<
                    P,
                    unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int,
                >(max_parallel_threads),
                test_cancel: cast::<P, unsafe extern "C" fn(*mut c_void) -> bool>(test_cancel),
            })
        }
    })
    .as_ref()
}

/// One reference to a live `os_workgroup` object.
pub(crate) struct RawWorkgroup {
    object: NonNull<c_void>,
    api: &'static Api,
}

// SAFETY: `os_workgroup` objects are atomically reference-counted, and every function called
// through a shared handle may be called from any thread.
unsafe impl Send for RawWorkgroup {}
// SAFETY: as above; `&self` methods only read the pointer and call those functions.
unsafe impl Sync for RawWorkgroup {}

impl RawWorkgroup {
    /// Takes a new reference; `None` for null or on a system without workgroups.
    ///
    /// # Safety
    /// `object` is null or a live `os_workgroup` for the whole call.
    pub(crate) unsafe fn retain(object: *mut c_void) -> Option<Self> {
        let (object, api) = (NonNull::new(object)?, api()?);
        // SAFETY: `object` is a live OS object, as our caller promises.
        unsafe { (api.retain)(object.as_ptr()) };
        Some(Self { object, api })
    }

    pub(crate) fn as_ptr(&self) -> *const () {
        self.object.as_ptr().cast_const().cast()
    }

    pub(crate) fn max_parallel_threads(&self) -> usize {
        // SAFETY: the object is live while `self` holds its reference; null attributes are
        // documented as allowed.
        let n =
            unsafe { (self.api.max_parallel_threads)(self.object.as_ptr(), std::ptr::null_mut()) };
        usize::try_from(n).unwrap_or(0)
    }

    pub(crate) fn join(&self) -> Result<RawToken, WorkgroupError> {
        let mut token = JoinToken([0; 64]);
        // SAFETY: the object is live, and `token` is writable and at least as large and as
        // aligned as the structure the OS fills in.
        match unsafe { (self.api.join)(self.object.as_ptr(), &mut token) } {
            0 => Ok(RawToken {
                workgroup: self.clone(),
                token,
            }),
            libc::EALREADY => Err(WorkgroupError::AlreadyJoined),
            // SAFETY: the object is live.
            _ if unsafe { (self.api.test_cancel)(self.object.as_ptr()) } => {
                Err(WorkgroupError::Cancelled)
            }
            os_error => Err(WorkgroupError::JoinFailed { os_error }),
        }
    }
}

impl Clone for RawWorkgroup {
    fn clone(&self) -> Self {
        // SAFETY: the object is live while `self` holds its reference.
        unsafe { (self.api.retain)(self.object.as_ptr()) };
        Self { ..*self }
    }
}

impl Drop for RawWorkgroup {
    fn drop(&mut self) {
        // SAFETY: gives back the one reference this value owns.
        unsafe { (self.api.release)(self.object.as_ptr()) };
    }
}

impl PartialEq for RawWorkgroup {
    fn eq(&self, other: &Self) -> bool {
        self.object == other.object
    }
}

impl Eq for RawWorkgroup {}

/// A thread's membership of a workgroup, left on drop. It must stay on the thread that joined;
/// `WorkgroupToken`, its only owner, is not `Send`.
pub(crate) struct RawToken {
    workgroup: RawWorkgroup,
    token: JoinToken,
}

impl Drop for RawToken {
    fn drop(&mut self) {
        // SAFETY: `token` was filled in by joining this live object on this same thread, and
        // is used up once, here.
        unsafe { (self.workgroup.api.leave)(self.workgroup.object.as_ptr(), &mut self.token) };
    }
}

type TimeConstraint = libc::thread_time_constraint_policy;

/// The calling thread's Mach port. No reference is added, so there is nothing to release.
fn this_thread() -> libc::thread_act_t {
    // SAFETY: pthread_self() names the calling thread, which is alive for the whole call.
    unsafe { libc::pthread_mach_thread_np(libc::pthread_self()) }
}

/// The calling thread's time constraint, or `None` if it has another policy.
fn time_constraint() -> Option<TimeConstraint> {
    let mut policy = TimeConstraint {
        period: 0,
        computation: 0,
        constraint: 0,
        preemptible: 0,
    };
    let mut count = libc::THREAD_TIME_CONSTRAINT_POLICY_COUNT;
    // In: ask for the thread's own values. Out: true if it has none and got the defaults.
    let mut is_default = 0;
    // SAFETY: `policy`, `count` and `is_default` are valid, aligned and writable for the whole
    // call, and `count` is the size of `policy` in natural_t words, as the flavour requires.
    let r = unsafe {
        libc::thread_policy_get(
            this_thread(),
            libc::THREAD_TIME_CONSTRAINT_POLICY as _,
            (&raw mut policy).cast(),
            &mut count,
            &mut is_default,
        )
    };
    (r == 0 && is_default == 0).then_some(policy)
}

fn set_time_constraint(mut policy: TimeConstraint) -> Result<(), Option<i32>> {
    // SAFETY: `policy` is a valid, aligned structure that outlives the call, and the count is
    // its size in natural_t words, as the flavour requires.
    let r = unsafe {
        libc::thread_policy_set(
            this_thread(),
            libc::THREAD_TIME_CONSTRAINT_POLICY as _,
            (&raw mut policy).cast(),
            libc::THREAD_TIME_CONSTRAINT_POLICY_COUNT,
        )
    };
    if r == 0 { Ok(()) } else { Err(Some(r)) }
}

/// Puts the calling thread's previous policy back on drop: `None` is the standard policy.
pub(crate) struct Restore(Option<TimeConstraint>);

impl std::fmt::Debug for Restore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let previous = if self.0.is_some() {
            "time constraint"
        } else {
            "standard"
        };
        f.debug_tuple("Restore").field(&previous).finish()
    }
}

impl Drop for Restore {
    fn drop(&mut self) {
        if let Some(previous) = self.0
            && set_time_constraint(previous).is_ok()
        {
            return;
        }
        let mut none = 0;
        // SAFETY: the standard policy carries no data: its count is 0, so the kernel reads
        // nothing through the pointer, which is valid anyway.
        unsafe {
            libc::thread_policy_set(
                this_thread(),
                libc::THREAD_STANDARD_POLICY as _,
                &mut none,
                libc::THREAD_STANDARD_POLICY_COUNT as _,
            )
        };
    }
}

/// `syrp-thread` maps the request; this adds the way back, which its guard does not have.
pub(crate) fn enter_realtime(
    options: &RealtimeOptions,
) -> Result<(SchedulingGrant, Option<Restore>), Refusal> {
    let previous = time_constraint();
    match syrp_thread::promote_current_thread(options) {
        Ok(_guard) => Ok((SchedulingGrant::TimeConstraint, Some(Restore(previous)))),
        Err(ThreadError::PriorityRefused { os_error, .. }) => Err(Refusal::new(os_error)),
        Err(_) => Err(Refusal::new(None)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RealtimeRequest, promote_current_thread};

    fn on_a_new_thread(f: impl FnOnce() + Send + 'static) {
        std::thread::spawn(f).join().unwrap();
    }

    #[test]
    fn b5_time_constraint_is_applied_and_undone() {
        on_a_new_thread(|| {
            assert!(time_constraint().is_none());
            let request = RealtimeRequest::for_audio(48_000.0, 480).unwrap();
            let promotion = promote_current_thread(&request).unwrap();
            assert_eq!(promotion.grant(), SchedulingGrant::TimeConstraint);
            assert!(time_constraint().is_some());
            drop(promotion);
            assert!(time_constraint().is_none());
        });
    }

    #[test]
    fn b5_a_previous_time_constraint_comes_back() {
        on_a_new_thread(|| {
            let outer = RealtimeRequest::for_audio(48_000.0, 480).unwrap();
            let inner = RealtimeRequest::for_audio(48_000.0, 960).unwrap();
            let outer = promote_current_thread(&outer).unwrap();
            let period = || time_constraint().map(|p| p.period);
            let before = period().unwrap();
            let inner = promote_current_thread(&inner).unwrap();
            assert!(period().unwrap() > before);
            drop(inner);
            assert_eq!(period(), Some(before));
            drop(outer);
            assert_eq!(period(), None);
        });
    }
}
