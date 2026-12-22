// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! macOS and iOS: `os_workgroup`.
//!
//! The workgroup functions arrived in macOS 11 and iOS 14, later than Rust's oldest supported
//! system, so they are looked up at run time; linking them would stop the program from
//! starting on an older one.

use std::ffi::{CStr, c_int, c_void};
use std::ptr::NonNull;
use std::sync::OnceLock;

use crate::WorkgroupError;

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
